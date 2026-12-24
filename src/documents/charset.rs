//! Letters of the character sets from before Unicode that old documents and
//! mail are still full of: those with one byte to a letter.

use crate::index::canonical;

/// What the bytes from 0x80 on stand for. Those below are ASCII in all.
pub type Page = [u16; 128];

/// The page Windows knows by this number.
pub fn numbered(number: u32) -> Option<&'static Page> {
    Some(match number {
        1250 => &CENTRAL,
        1251 => &CYRILLIC,
        1252 => &WESTERN,
        1253 => &GREEK,
        1254 => &TURKISH,
        _ => return None,
    })
}

/// The page of plain text that is not Unicode: the computer's own on
/// Windows, where it is one of these, and otherwise that of Western Europe.
pub fn usual() -> &'static Page {
    #[cfg(windows)]
    // SAFETY: it takes nothing and only reads a setting.
    if let Some(own) = numbered(unsafe { windows_sys::Win32::Globalization::GetACP() }) {
        return own;
    }
    &WESTERN
}

/// Each byte of a page as the byte of its small letter.
pub fn small(page: &Page) -> [u8; 256] {
    std::array::from_fn(|byte| {
        let byte = byte as u8;
        if byte.is_ascii() {
            return byte.to_ascii_lowercase();
        }
        encode(
            page,
            &canonical(letter(page, byte).encode_utf8(&mut [0; 4])),
        )
        .filter(|b| b.len() == 1 && !b.is_ascii())
        .map_or(byte, |b| b[0])
    })
}

/// Text as this page writes it, if it has all the letters.
pub fn encode(page: &Page, text: &str) -> Option<Vec<u8>> {
    text.chars()
        .map(|c| match u8::try_from(c) {
            Ok(byte) if byte.is_ascii() => Some(byte),
            _ => {
                let at = page.iter().position(|&l| u32::from(l) == u32::from(c))?;
                Some(at as u8 | 0x80)
            }
        })
        .collect()
}

/// The page mail and web pages call by this name. None for UTF-8, and for
/// what is not known, which is then read as UTF-8.
pub fn named(name: &[u8]) -> Option<&'static Page> {
    let name = std::str::from_utf8(name).ok()?.to_ascii_lowercase();
    if let Some(number) = name.strip_prefix("windows-").or(name.strip_prefix("cp")) {
        return numbered(number.parse().ok()?);
    }
    Some(match &name[..] {
        // Nearly the same, and often one is meant where the other is said.
        "iso-8859-1" | "iso-8859-15" | "latin1" => &WESTERN,
        "iso-8859-2" => &LATIN2,
        "iso-8859-7" => &GREEK,
        "iso-8859-9" => &TURKISH,
        "koi8-r" | "koi8-u" => &KOI8,
        _ => return None,
    })
}

/// Put `bytes` at the end of `into` as UTF-8. With no page they are that.
pub fn decode(page: Option<&Page>, bytes: &[u8], into: &mut Vec<u8>) {
    let Some(page) = page else {
        return into.extend_from_slice(bytes);
    };
    for &byte in bytes {
        put(letter(page, byte), into);
    }
}

pub fn letter(page: &Page, byte: u8) -> char {
    match byte.checked_sub(0x80) {
        None => byte.into(),
        Some(at) => char::from_u32(page[usize::from(at)].into()).unwrap_or('?'),
    }
}

pub fn put(letter: char, into: &mut Vec<u8>) {
    into.extend_from_slice(letter.encode_utf8(&mut [0; 4]).as_bytes());
}

/// The letter that the UTF-16 `unit` ends. The first half of a pair waits in
/// `half` for the second.
pub fn unit(unit: u16, half: &mut u16) -> Option<char> {
    let first = u32::from(std::mem::take(half));
    let code = u32::from(unit);
    match unit {
        0xd800..0xdc00 => {
            *half = unit;
            None
        }
        0xdc00..0xe000 if first != 0 => {
            char::from_u32(0x10000 + ((first - 0xd800) << 10) + (code - 0xdc00))
        }
        _ => Some(char::from_u32(code).unwrap_or('\u{fffd}')),
    }
}

// The page whose last letters are these, all of them at most U+FFFF. A ? is
// where it has none.
const fn page(letters: &str) -> Page {
    let text = letters.as_bytes();
    let mut page = [b'?' as u16; 128];
    let (mut from, mut to) = (text.len(), 128);
    while from > 0 {
        let (mut code, mut shift) = (0, 0);
        from -= 1;
        while text[from] & 0xc0 == 0x80 {
            code |= ((text[from] & 0x3f) as u16) << shift;
            shift += 6;
            from -= 1;
        }
        let lead = text[from] as u16;
        to -= 1;
        page[to] = code
            | match shift {
                0 => lead,
                6 => (lead & 0x1f) << 6,
                _ => (lead & 0xf) << 12,
            };
    }
    page
}

static CENTRAL: Page = page(
    "€?‚?„…†‡?‰Š‹ŚŤŽŹ?‘’“”•–—?™š›śťžź\u{a0}ˇ˘Ł¤Ą¦§¨©Ş«\
     ¬\u{ad}®Ż°±˛ł´µ¶·¸ąş»Ľ˝ľżŔÁÂĂÄĹĆÇČÉĘËĚÍÎĎĐŃŇÓÔŐÖ×ŘŮÚŰÜÝŢßŕáâăäĺćçčéęëěíîďđńňóôőö÷řůú\
     űüýţ˙",
);
static CYRILLIC: Page = page(
    "ЂЃ‚ѓ„…†‡€‰Љ‹ЊЌЋЏђ‘’“”•–—?™љ›њќћџ\u{a0}ЎўЈ¤Ґ¦§Ё©Є«¬\u{ad}®Ї°±Ііґµ¶·ё№є»јЅѕїАБВ\
     ГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдежзийклмнопрстуфхцчшщъыьэюя",
);
pub static WESTERN: Page = page(
    "€?‚ƒ„…†‡ˆ‰Š‹Œ?Ž??‘’“”•–—˜™š›œ?žŸ\u{a0}¡¢£¤¥¦§¨©ª«\
     ¬\u{ad}®¯°±²³´µ¶·¸¹º»¼½¾¿ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞßàáâãäåæçèéêëìíîïðñòóôõö÷øùú\
     ûüýþÿ",
);
static GREEK: Page = page(
    "€?‚ƒ„…†‡?‰?‹?????‘’“”•–—\
     ?™?›????\u{a0}΅Ά£¤¥¦§¨©?«¬\u{ad}®―°\
     ±²³΄µ¶·ΈΉΊ»Ό½ΎΏΐΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡ?ΣΤΥΦΧΨΩΪΫάέήίΰαβγδεζηθικλμνξοπρςστυφχψωϊϋόύ\
     ώ?",
);
static TURKISH: Page = page(
    "€?‚ƒ„…†‡ˆ‰Š‹Œ????‘’“”•–—˜™š›œ??Ÿ\
     \u{a0}¡¢£¤¥¦§¨©ª«¬\u{ad}®¯°±²³´µ¶·¸¹º»¼½¾¿ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏĞÑÒÓÔÕÖ×ØÙÚÛÜİŞßàáâãäåæçèé\
     êëìíîïğñòóôõö÷øùúûüışÿ",
);
static LATIN2: Page = page(
    "\u{a0}Ą˘Ł¤ĽŚ§¨ŠŞŤŹ\u{ad}ŽŻ°ą˛ł´ľśˇ¸šşťź˝žżŔÁÂĂÄĹĆÇČÉĘËĚÍÎĎĐŃŇÓÔŐÖ×ŘŮÚŰÜÝŢßŕáâăäĺćçčé\
     ęëěíîďđńňóôőö÷řůúűüýţ˙",
);
static KOI8: Page = page(
    "─│┌┐└┘├┤┬┴┼▀▄█▌▐░▒▓⌠■∙√≈≤≥\u{a0}⌡°²·÷═║╒ё╓╔╕╖╗╘╙╚╛╜╝╞╟╠╡Ё╢╣╤╥╦╧╨╩╪╫╬©юабцдефгхийклмн\
     опярстужвьызшэщчъЮАБЦДЕФГХИЙКЛМНОПЯРСТУЖВЬЫЗШЭЩЧЪ",
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_letters_are_found_for_large_ones() {
        let small_of = |page: &Page, text: &str| -> Vec<u8> {
            let small = small(page);
            let bytes = encode(page, text).unwrap();
            bytes.iter().map(|&b| small[usize::from(b)]).collect()
        };
        for (number, large, low) in [
            (1252, "MÜLLER ŠŽŒŸ ×ß", "müller šžœÿ ×ß"),
            (1251, "ПРИВЕТ Ё", "привет ё"),
            (1250, "ŁÓDŹ", "łódź"),
            (1253, "ΟΔΌΣ ς", "οδόσ σ"),
        ] {
            let page = numbered(number).unwrap();
            assert_eq!(small_of(page, large), encode(page, low).unwrap());
            // A byte that stands for nothing is not taken for a ?.
            let small = small(page);
            assert!((0x80..=0xff_usize).all(|b| !small[b].is_ascii()));
        }
        assert_eq!(encode(&WESTERN, "Łódź"), None);
        assert!(cfg!(windows) || *usual() == WESTERN);
    }

    #[test]
    fn letters_are_where_their_page_has_them() {
        let read = |name: &str, bytes: &[u8]| {
            let mut all = vec![];
            decode(named(name.as_bytes()), bytes, &mut all);
            String::from_utf8(all).unwrap()
        };
        assert_eq!(read("Windows-1252", b"\x80 caf\xe9 \xff"), "€ café ÿ");
        assert_eq!(read("ISO-8859-1", b"\xa1\xbf"), "¡¿");
        assert_eq!(read("iso-8859-2", b"\xb1\xea\xa1\xff"), "ąęĄ˙");
        assert_eq!(read("cp1250", b"\xb9\xea\x8c"), "ąęŚ");
        assert_eq!(read("windows-1251", b"\xcf\xf0\xe8\xe2\xe5\xf2"), "Привет");
        assert_eq!(read("koi8-r", b"\xf0\xd2\xc9\xd7\xc5\xd4"), "Привет");
        assert_eq!(read("windows-1253", b"\xc1\xf9\x80"), "Αω€");
        assert_eq!(read("windows-1254", b"\xfd\xde"), "ıŞ");
        assert_eq!(read("utf-8", "é".as_bytes()), "é");
        let mut half = 0;
        assert_eq!(unit(0xd83d, &mut half), None);
        assert_eq!(unit(0xde00, &mut half), Some('\u{1f600}'));
        assert_eq!(unit(0xde00, &mut half), Some('\u{fffd}'));
    }
}
