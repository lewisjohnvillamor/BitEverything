//! PDFs that are encrypted but open without a password, as those that only
//! say not to print or copy do. The empty password is the only one tried.
//! None of this keeps a secret, so it is written to be small.
use super::{
    super::Stop,
    syntax::{get, name, token, unescape, whole},
};

/// Takes the encryption off the data of one stream.
pub enum Cipher {
    None,
    Rc4(Box<Rc4>),
    // The block before, none at the start: the first is no data.
    Aes(Box<Aes>, Option<[u8; 16]>),
}

impl Cipher {
    /// Decrypt `data`, what follows the last piece. Returns how much of it is
    /// data, at the start.
    pub fn apply(&mut self, data: &mut [u8]) -> usize {
        match self {
            Self::None => data.len(),
            Self::Rc4(rc4) => {
                rc4.apply(data);
                data.len()
            }
            Self::Aes(aes, before) => {
                let mut to = 0;
                for from in (0..data.len() / 16 * 16).step_by(16) {
                    let mut block = [0; 16];
                    block.copy_from_slice(&data[from..from + 16]);
                    if let Some(before) = before.replace(block) {
                        data[to..to + 16].copy_from_slice(&aes.decrypt(block, before));
                        to += 16;
                    }
                }
                to
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Rc4,
    Aes128,
    Aes256,
}

/// The key to a file.
pub struct Lock {
    key: Vec<u8>,
    // None if streams are not encrypted.
    way: Option<Way>,
}

impl Lock {
    /// From the file's `Encrypt` dictionary, with nothing left to look up, and
    /// the first half of its `ID`.
    pub fn open(dict: &[u8], id: &[u8]) -> Result<Self, Stop> {
        Self::try_open(dict, id).ok_or(Stop::Unreadable)
    }

    fn try_open(dict: &[u8], id: &[u8]) -> Option<Self> {
        let int = |key: &[u8]| whole(get(dict, key)?);
        let bytes = |key: &[u8]| {
            let mut bytes = vec![];
            unescape(token(get(dict, key)?, &mut 0)?, &mut bytes);
            Some(bytes)
        };
        if name(get(dict, b"Filter")?)? != b"Standard" {
            return None;
        }
        let (version, revision) = (int(b"V")?, int(b"R")?);
        let way = if version < 4 {
            Some(Way::Rc4)
        } else {
            let filter = name(get(dict, b"StmF").unwrap_or(b"/Identity"))?;
            match get(dict, b"CF").and_then(|all| get(all, filter)) {
                Some(filter) => match get(filter, b"CFM")? {
                    b"/V2" => Some(Way::Rc4),
                    b"/AESV2" => Some(Way::Aes128),
                    b"/AESV3" => Some(Way::Aes256),
                    _ => None,
                },
                None => None,
            }
        };
        let user = bytes(b"U")?;
        let key = if version == 5 {
            let user = user.get(..48)?;
            let check = |salt: &[u8]| match revision {
                5 => sha256(salt),
                _ => slow_hash(salt),
            };
            if check(&user[32..40]) != user[..32] {
                return None;
            }
            let aes = Aes::new(&check(&user[40..48]));
            let sealed = bytes(b"UE")?;
            let (first, second) = (*sealed.first_chunk()?, *sealed.get(16..)?.first_chunk()?);
            [aes.decrypt(first, [0; 16]), aes.decrypt(second, first)].concat()
        } else {
            let len = match (version, int(b"Length")) {
                (1, _) => 5,
                (4, _) => 16,
                (_, bits) => (bits.unwrap_or(40) / 8).clamp(5, 16) as usize,
            };
            // Written with a sign or without.
            let allowed = std::str::from_utf8(get(dict, b"P")?).ok()?;
            let allowed = allowed.parse::<i64>().ok()? as u32;
            let mut all = [&EMPTY, bytes(b"O")?.get(..32)?].concat();
            all.extend_from_slice(&allowed.to_le_bytes());
            all.extend_from_slice(id);
            if version == 4 && get(dict, b"EncryptMetadata") == Some(b"false") {
                all.extend_from_slice(&[0xff; 4]);
            }
            let mut key = md5(&all);
            if revision > 2 {
                for _ in 0..50 {
                    key = md5(&key[..len]);
                }
            }
            let key = key[..len].to_vec();
            // What the empty password makes of it is in the file.
            let mut check = EMPTY.to_vec();
            if revision > 2 {
                check.extend_from_slice(id);
                check = md5(&check).to_vec();
            }
            for round in 0..if revision > 2 { 20 } else { 1 } {
                let key: Vec<u8> = key.iter().map(|b| b ^ round).collect();
                Rc4::new(&key).apply(&mut check);
            }
            if !user.starts_with(&check) {
                return None;
            }
            key
        };
        Some(Self { key, way })
    }

    /// For the stream that object `number` is.
    pub fn cipher(&self, number: u32, generation: u32) -> Cipher {
        let Some(way) = self.way else {
            return Cipher::None;
        };
        if way == Way::Aes256 {
            return Cipher::Aes(Box::new(Aes::new(&self.key)), None);
        }
        let mut key = self.key.clone();
        key.extend_from_slice(&number.to_le_bytes()[..3]);
        key.extend_from_slice(&generation.to_le_bytes()[..2]);
        if way == Way::Aes128 {
            key.extend_from_slice(b"sAlT");
        }
        let hash = md5(&key);
        if way == Way::Aes128 {
            return Cipher::Aes(Box::new(Aes::new(&hash)), None);
        }
        Cipher::Rc4(Box::new(Rc4::new(&hash[..(self.key.len() + 5).min(16)])))
    }
}

// What a password shorter than 32 bytes is filled up with, all of an empty one.
const EMPTY: [u8; 32] = *b"\x28\xbf\x4e\x5e\x4e\x75\x8a\x41\x64\x00\x4e\x56\xff\xfa\x01\x08\
    \x2e\x2e\x00\xb6\xd0\x68\x3e\x80\x2f\x0c\xa9\xfe\x64\x53\x69\x7a";

pub struct Rc4 {
    state: [u8; 256],
    i: u8,
    j: u8,
}

impl Rc4 {
    fn new(key: &[u8]) -> Self {
        let mut state = std::array::from_fn(|i| i as u8);
        let mut j = 0_u8;
        for i in 0..256 {
            j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
            state.swap(i, j.into());
        }
        Self { state, i: 0, j: 0 }
    }

    fn apply(&mut self, data: &mut [u8]) {
        for byte in data {
            self.i = self.i.wrapping_add(1);
            let a = self.state[usize::from(self.i)];
            self.j = self.j.wrapping_add(a);
            let b = self.state[usize::from(self.j)];
            self.state.swap(self.i.into(), self.j.into());
            *byte ^= self.state[usize::from(a.wrapping_add(b))];
        }
    }
}

// The hashes are of a few kilobytes at most, so each is padded in memory.
fn pad(data: &[u8], block: usize, bits: &[u8]) -> Vec<u8> {
    let mut all = data.to_vec();
    all.push(0x80);
    all.resize(
        (all.len() + block / 8).next_multiple_of(block) - bits.len(),
        0,
    );
    all.extend_from_slice(bits);
    all
}

fn md5(data: &[u8]) -> [u8; 16] {
    const TURNS: [[u32; 4]; 4] = [
        [7, 12, 17, 22],
        [5, 9, 14, 20],
        [4, 11, 16, 23],
        [6, 10, 15, 21],
    ];
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in pad(data, 64, &(data.len() as u64 * 8).to_le_bytes())
        .as_chunks::<64>()
        .0
    {
        let words = block.as_chunks::<4>().0;
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (mix, at) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), 5 * i + 1),
                2 => (b ^ c ^ d, 3 * i + 5),
                _ => (c ^ (b | !d), 7 * i),
            };
            let sine = (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32;
            let sum = a.wrapping_add(mix).wrapping_add(sine);
            let sum = sum.wrapping_add(u32::from_le_bytes(words[at % 16]));
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(sum.rotate_left(TURNS[i / 16][i % 4]));
        }
        for (s, x) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(x);
        }
    }
    let mut hash = [0; 16];
    for (to, word) in hash.chunks_exact_mut(4).zip(state) {
        to.copy_from_slice(&word.to_le_bytes());
    }
    hash
}

// SHA-256 and SHA-512 differ in the size of a word, the rounds and how far
// bits are turned. The numbers of the one are the first half of the other's.
macro_rules! sha {
    ($name:ident, $word:ty, $half:expr, $rounds:expr, $turns:expr) => {
        fn $name(data: &[u8], start: [u64; 8]) -> [u8; 64] {
            const T: [u32; 12] = $turns;
            const WORD: usize = size_of::<$word>();
            let mut state = start.map(|s| (s >> $half) as $word);
            let bits = (data.len() as u64 * 8).to_be_bytes();
            for block in pad(data, 16 * WORD, &bits).as_chunks::<{ 16 * WORD }>().0 {
                let mut w = [0; $rounds];
                for (word, bytes) in w.iter_mut().zip(block.as_chunks::<WORD>().0) {
                    *word = <$word>::from_be_bytes(*bytes);
                }
                let turn = |x: $word, by: usize| x.rotate_right(T[by]) ^ x.rotate_right(T[by + 1]);
                for i in 16..$rounds {
                    let (x, y): ($word, $word) = (w[i - 15], w[i - 2]);
                    w[i] = w[i - 16]
                        .wrapping_add(turn(x, 0) ^ x >> T[2])
                        .wrapping_add(w[i - 7])
                        .wrapping_add(turn(y, 3) ^ y >> T[5]);
                }
                let mut s = state;
                for i in 0..$rounds {
                    let [a, b, c, d, e, f, g, h] = s;
                    let x = h
                        .wrapping_add(turn(e, 6) ^ e.rotate_right(T[8]))
                        .wrapping_add((e & f) ^ (!e & g))
                        .wrapping_add((CUBES[i] >> $half) as $word)
                        .wrapping_add(w[i]);
                    let y = (turn(a, 9) ^ a.rotate_right(T[11]))
                        .wrapping_add((a & b) ^ (a & c) ^ (b & c));
                    s = [x.wrapping_add(y), a, b, c, d.wrapping_add(x), e, f, g];
                }
                for (to, x) in state.iter_mut().zip(s) {
                    *to = to.wrapping_add(x);
                }
            }
            let mut hash = [0; 64];
            for (to, word) in hash.chunks_exact_mut(WORD).zip(state) {
                to.copy_from_slice(&word.to_be_bytes());
            }
            hash
        }
    };
}
sha!(
    sha_32,
    u32,
    32,
    64,
    [7, 18, 3, 17, 19, 10, 6, 11, 25, 2, 13, 22]
);
sha!(
    sha_64,
    u64,
    0,
    80,
    [1, 8, 7, 19, 61, 6, 14, 18, 41, 28, 34, 39]
);

// The roots of the first primes that the hashes are made with.
#[rustfmt::skip]
const SQUARES: [u64; 8] = [
    0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
    0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
];
// And of the next eight, for SHA-384.
#[rustfmt::skip]
const NEXT: [u64; 8] = [
    0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
    0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
];
#[rustfmt::skip]
const CUBES: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(&sha_32(data, SQUARES)[..32]);
    hash
}

// The hash of the newest files, made slow on purpose: at least 64 rounds,
// and as many more as the last byte says.
fn slow_hash(salt: &[u8]) -> [u8; 32] {
    let mut key = sha256(salt).to_vec();
    for round in 1.. {
        let mut data = key.repeat(64);
        let mut before = [0; 16];
        before.copy_from_slice(&key[16..32]);
        let aes = Aes::new(&key[..16]);
        for block in data.as_chunks_mut::<16>().0 {
            before = aes.encrypt(std::array::from_fn(|i| block[i] ^ before[i]));
            *block = before;
        }
        key = match data[..16].iter().map(|b| u32::from(*b)).sum::<u32>() % 3 {
            0 => sha256(&data).to_vec(),
            1 => sha_64(&data, NEXT)[..48].to_vec(),
            _ => sha_64(&data, SQUARES).to_vec(),
        };
        if round >= 64 && i32::from(before[15]) <= round - 32 {
            break;
        }
    }
    let mut hash = [0; 32];
    hash.copy_from_slice(&key[..32]);
    hash
}

// Twice, in the arithmetic of AES.
const fn twice(x: u8) -> u8 {
    (x << 1) ^ ((x >> 7) * 0x1b)
}

// What AES puts in place of each byte, and the way back.
const SWAPS: [[u8; 256]; 2] = {
    let mut swaps = [[0; 256]; 2];
    swaps[0][0] = 0x63;
    swaps[1][0x63] = 0;
    // Every byte but 0 is a power of 3. The other way round, by a third at
    // a time, is what undoes it.
    let (mut p, mut q) = (1_u8, 1_u8);
    while p != 1 || swaps[0][1] == 0 {
        p ^= twice(p);
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        q ^= (q >> 7) * 0x09;
        let s = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        swaps[0][p as usize] = s ^ 0x63;
        swaps[1][(s ^ 0x63) as usize] = p;
    }
    swaps
};

pub struct Aes {
    keys: [[u8; 16]; 15],
    rounds: usize,
}

impl Aes {
    // From a key of 16 bytes or 32.
    fn new(key: &[u8]) -> Self {
        let len = key.len() / 4;
        let rounds = len + 6;
        let mut words = [[0; 4]; 60];
        words[..len].copy_from_slice(key.as_chunks::<4>().0);
        let mut extra = 1;
        for i in len..4 * (rounds + 1) {
            let mut word: [u8; 4] = words[i - 1];
            if i % len == 0 {
                word.rotate_left(1);
            }
            if i % len == 0 || (len == 8 && i % 8 == 4) {
                word = word.map(|b| SWAPS[0][usize::from(b)]);
            }
            if i % len == 0 {
                word[0] ^= extra;
                extra = twice(extra);
            }
            words[i] = std::array::from_fn(|at| words[i - len][at] ^ word[at]);
        }
        let keys = std::array::from_fn(|i| std::array::from_fn(|at| words[4 * i + at / 4][at % 4]));
        Self { keys, rounds }
    }

    fn encrypt(&self, mut block: [u8; 16]) -> [u8; 16] {
        for (round, key) in self.keys[..=self.rounds].iter().enumerate() {
            if round > 0 {
                block = std::array::from_fn(|i| SWAPS[0][usize::from(block[(i * 5) % 16])]);
            }
            if round > 0 && round < self.rounds {
                mix(&mut block);
            }
            block = std::array::from_fn(|i| block[i] ^ key[i]);
        }
        block
    }

    // One block, of which the one `before` it was made part.
    fn decrypt(&self, mut block: [u8; 16], before: [u8; 16]) -> [u8; 16] {
        for (round, key) in self.keys[..=self.rounds].iter().enumerate().rev() {
            block = std::array::from_fn(|i| block[i] ^ key[i]);
            if round > 0 && round < self.rounds {
                // Mixing four times over changes nothing, so three undo one.
                for _ in 0..3 {
                    mix(&mut block);
                }
            }
            if round > 0 {
                block = std::array::from_fn(|i| SWAPS[1][usize::from(block[(i * 13) % 16])]);
            }
        }
        std::array::from_fn(|i| block[i] ^ before[i])
    }
}

fn mix(block: &mut [u8; 16]) {
    for column in block.as_chunks_mut::<4>().0 {
        let all = column[0] ^ column[1] ^ column[2] ^ column[3];
        let was = *column;
        for i in 0..4 {
            column[i] ^= all ^ twice(was[i] ^ was[(i + 1) % 4]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let mut bytes = vec![];
        unescape(
            super::super::syntax::Token::Hex(text.as_bytes()),
            &mut bytes,
        );
        bytes
    }

    // The examples that come with each of them.
    #[test]
    fn hashes_and_ciphers_are_the_known_ones() {
        assert_eq!(md5(b"abc")[..], hex("900150983cd24fb0d6963f7d28e17f72"));
        assert_eq!(
            sha256(b"abc")[..],
            hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            sha_64(b"abc", NEXT)[..48],
            hex("cb00753f45a35e8bb5a03d699ac65007272c32ab0eded163\
                1a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7")
        );
        let mut text = *b"Plaintext";
        Rc4::new(b"Key").apply(&mut text);
        assert_eq!(text[..], hex("BBF316E8D940AF0AD3"));
        let plain: [u8; 16] = std::array::from_fn(|i| i as u8 * 0x11);
        for (len, sealed) in [
            (16, "69c4e0d86a7b0430d8cdb78070b4c55a"),
            (32, "8ea2b7ca516745bfeafc49904b496089"),
        ] {
            let key: Vec<u8> = (0..len).collect();
            let aes = Aes::new(&key);
            let block = aes.encrypt(plain);
            assert_eq!(block[..], hex(sealed));
            assert_eq!(aes.decrypt(block, [0; 16]), plain);
        }
    }

    // What another program made of `(Amber lighthouse) Tj` and no password.
    #[test]
    fn files_that_open_without_a_password_are_read() {
        const O: &str = "/O<77b8fb098022d3ab34237ea5643c08710ea5123fc5f88bf993a68cca5f12b40f>";
        const U: &str = "/U<cb938ee6856d756458f928176c7e45910021446990b9e4114071a4d9104984c1>";
        let filter = |way| format!("/CF<</StdCF<</CFM/{way}>>>>/StmF/StdCF");
        for (dict, data) in [
            (
                "/V 1/R 2/P -12/O<d8a81f2f756b03f0e776376607dc67c098531ac3e51f6e5cf0fc1473b1ce0975>\
                 /U<6ddaa32d9a32d17ef5673e6c9f2871e1b48d7303f1a5841af7dd0495dad30725>"
                    .to_owned(),
                "50608a7570525875f6802f0f3969a4858610745755",
            ),
            (
                format!("/V 2/R 3/Length 128/P -1028{O}{U}"),
                "cc6f3304224d64ef3c822e5771f6ab2ef7e8035c0e",
            ),
            (
                format!("/V 4/R 4/Length 128/P 4294966268{O}{U}{}", filter("AESV2")),
                "bdd6f4d2db6fc9dae3ad754c564e8260efb09771a892ad09c977293dab3a5d22\
                 7169dcdfc82523cb5fe80d75092dc117",
            ),
            (
                format!(
                    "/V 5/R 6/U<f59a1c0f4ad9240aab6cfcd619cac36af7058319207971d5abe174c3f2e02d91\
                     86ca5aef96a17fecfc40cf053b0f904b>/UE<625e3d166b22c052132d37643dfa93b8\
                     6ccbae5da6047e94dbd53756da17047f>{}",
                    filter("AESV3")
                ),
                "ce5090125554a4c92f98ab28317bada4487769032d6864727793817929ed747d\
                 a70fafdda0d39c4e97ca3eca2446f048",
            ),
        ] {
            let dict = format!("<</Filter/Standard{dict}>>");
            let lock = Lock::open(dict.as_bytes(), b"0123456789abcdef").unwrap();
            for cut in [16, 32, 48] {
                let (mut cipher, mut all) = (lock.cipher(3, 0), vec![]);
                for piece in hex(data).chunks_mut(cut) {
                    let n = cipher.apply(piece);
                    all.extend_from_slice(&piece[..n]);
                }
                assert!(all.starts_with(b"(Amber lighthouse) Tj"), "{dict}");
            }
            // With another password, it stays closed.
            let other = dict.replace("/U<", "/U<00");
            assert!(Lock::open(other.as_bytes(), b"0123456789abcdef").is_err());
        }
    }

    // As text is written that is longer than one piece of it.
    #[test]
    fn long_text_in_letters_is_whole_under_a_cipher() {
        use super::super::{
            super::{Source, inflate::Inflate},
            filter::{Ascii, Method, Packed},
        };
        // Fours of `Man ` and fives of what stands for them, as in the
        // description of this way to write bytes.
        let (plain, letters) = (b"Man ".repeat(9000), b"9jqo^".repeat(9000));
        let mut sealed = [&letters[..], b"~>"].concat();
        sealed.resize(sealed.len().next_multiple_of(16), 16);
        let (aes, mut before) = (Aes::new(&[7; 16]), [9; 16]);
        let mut file = before.to_vec();
        for block in sealed.as_chunks::<16>().0 {
            before = aes.encrypt(std::array::from_fn(|i| block[i] ^ before[i]));
            file.extend(before);
        }
        let path = std::env::temp_dir().join(format!("bit-sealed-{}", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let from = std::fs::File::open(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let packed = Packed {
            at: 0,
            end: file.len() as u64,
            cipher: Cipher::Aes(Box::new(aes), None),
            ascii: Ascii::Base85,
            method: Method::Stored,
            rows: None,
        };
        let source = Source::new(&from, file.len() as u64, &|| false);
        let mut all = vec![];
        let mut out = |piece: &[u8]| {
            all.extend_from_slice(piece);
            Ok(())
        };
        let end = packed.unfold(&source, &mut Inflate::default(), &mut out);
        assert_eq!(end, Ok(()));
        assert!(all == plain, "{} of {} bytes", all.len(), plain.len());
    }
}
