//! RTF: text between control words, in groups that may hold text of their own
//! or nothing a reader sees.
use super::{
    Out, Source, Stop,
    charset::{self, Page},
    flow::Flow,
    window::Window,
};
use memchr::memchr3;

// Groups remembered one inside another, and fonts with their letters. No
// program comes near either.
const DEEP: usize = 1024;
const FONTS: usize = 4096;

#[derive(Clone, Copy)]
struct Group {
    shown: bool,
    // The table of fonts.
    fonts: bool,
    // A note or text box, set aside until the paragraph it hangs on ends.
    note: bool,
    // How many letters after \u stand in for it in old programs.
    instead: u32,
    page: Option<&'static Page>,
}

pub fn text(source: &Source, out: Out) -> Result<(), Stop> {
    let read = |at, into: &mut [u8]| source.read(at, into);
    let mut window = Window::new(1 << 14, &read);
    let mut flow = Flow::default();
    let mut usual = charset::numbered(1252);
    let mut fonts: Vec<(i32, Option<&'static Page>)> = vec![];
    let mut font = 0;
    let mut group = Group {
        shown: true,
        fonts: false,
        note: false,
        instead: 1,
        page: usual,
    };
    let mut groups = vec![];
    // Those open beyond what is remembered.
    let mut deeper = 0_u32;
    // After \*, which marks what old programs pass over.
    let mut star = false;
    let mut pass = 0;
    let mut half = 0;
    let mut line = vec![];
    let mut at = 0;
    loop {
        let data = window.at(at, 64)?;
        let Some(&first) = data.first() else {
            break;
        };
        let mut step = 1;
        match first {
            b'{' => {
                if groups.len() < DEEP {
                    groups.push(group);
                    group.note = false;
                } else {
                    deeper = deeper.saturating_add(1);
                }
                (star, pass) = (false, 0);
            }
            b'}' if deeper > 0 => deeper -= 1,
            b'}' => {
                if group.note {
                    flow.aside(false, true, out)?;
                }
                let Some(outer) = groups.pop() else {
                    break;
                };
                group = outer;
                pass = 0;
                // What follows the document is not part of it.
                if groups.is_empty() {
                    break;
                }
            }
            b'\\' => {
                let sign = data.get(1).copied().unwrap_or(b' ');
                step = 2;
                if !sign.is_ascii_alphabetic() {
                    line.clear();
                    match sign {
                        b'*' => star = true,
                        b'~' => line.push(b' '),
                        b'_' => line.push(b'-'),
                        b'\\' | b'{' | b'}' => line.push(sign),
                        b'\n' | b'\r' if group.shown => flow.pause(out)?,
                        b'\'' => {
                            let digits = data.get(2..4).unwrap_or_default();
                            step += digits.len();
                            let digits = std::str::from_utf8(digits).unwrap_or_default();
                            if let Ok(byte) = u8::from_str_radix(digits, 16) {
                                charset::decode(group.page, &[byte], &mut line);
                            }
                        }
                        _ => {}
                    }
                    if pass > 0 && !line.is_empty() {
                        pass -= 1;
                    } else if group.shown {
                        flow.give(&line, out)?;
                    }
                    at += step as u64;
                    continue;
                }
                let (word, number, len) = control(&data[1..]);
                step = 1 + len;
                pass = 0;
                let on = number != Some(0);
                match word {
                    b"u" => {
                        let unit = number.unwrap_or(0) as u16;
                        pass = group.instead;
                        if let Some(letter) = charset::unit(unit, &mut half)
                            && group.shown
                        {
                            flow.give(letter.encode_utf8(&mut [0; 4]).as_bytes(), out)?;
                        }
                    }
                    b"uc" => group.instead = number.unwrap_or(1).clamp(0, 64) as u32,
                    b"bin" => at += number.unwrap_or(0).max(0) as u64,
                    b"ansicpg" => {
                        usual = charset::numbered(number.unwrap_or(0) as u32);
                        group.page = usual;
                    }
                    b"fonttbl" => (group.fonts, group.shown) = (true, false),
                    b"f" if group.fonts => font = number.unwrap_or(0),
                    b"f" => {
                        let known = fonts.binary_search_by_key(&number.unwrap_or(0), |f| f.0);
                        group.page = known.map_or(usual, |i| fonts[i].1);
                    }
                    b"plain" => group.page = usual,
                    b"fcharset" if group.fonts => {
                        let page = match number.unwrap_or(1) {
                            0 => 1252,
                            161 => 1253,
                            162 => 1254,
                            204 => 1251,
                            238 => 1250,
                            // Of East Asia, with several bytes to a letter.
                            128..=136 => 0,
                            _ => {
                                at += step as u64;
                                continue;
                            }
                        };
                        if let Err(i) = fonts.binary_search_by_key(&font, |f| f.0)
                            && fonts.len() < FONTS
                        {
                            fonts.insert(i, (font, charset::numbered(page)));
                        }
                    }
                    // Text of their own, though old programs pass over some,
                    // and over what they are in.
                    b"footnote" | b"annotation" | b"shptxt" | b"dptxbxtext" | b"header"
                    | b"headerl" | b"headerr" | b"headerf" | b"footer" | b"footerl"
                    | b"footerr" | b"footerf" => {
                        group.shown = true;
                        if !group.note {
                            group.note = true;
                            flow.aside(true, true, out)?;
                        }
                    }
                    b"ud" | b"mr" => group.shown = true,
                    b"colortbl" | b"stylesheet" | b"info" | b"pict" | b"nonshppict"
                    | b"listtext" | b"pntext" | b"fldinst" | b"xe" | b"tc" => group.shown = false,
                    b"deleted" if on => group.shown = false,
                    _ if star => group.shown = false,
                    _ if !group.shown => {}
                    b"par" | b"sect" | b"page" | b"column" | b"line" | b"tab" | b"cell"
                    | b"nestcell" | b"row" | b"nestrow" => flow.pause(out)?,
                    b"emdash" => flow.give("\u{2014}".as_bytes(), out)?,
                    b"endash" => flow.give("\u{2013}".as_bytes(), out)?,
                    b"bullet" => flow.give("\u{2022}".as_bytes(), out)?,
                    b"lquote" | b"rquote" => flow.give(b"'", out)?,
                    b"ldblquote" | b"rdblquote" => flow.give(b"\"", out)?,
                    b"emspace" | b"enspace" | b"qmspace" => flow.give(b" ", out)?,
                    _ => {}
                }
                star = false;
            }
            b'\t' if group.shown => flow.pause(out)?,
            0..b' ' => {}
            _ => {
                let mut end = memchr3(b'\\', b'{', b'}', data).unwrap_or(data.len());
                if group.shown {
                    let rest = &data[..end];
                    end = rest.iter().position(|&b| b < b' ').unwrap_or(end);
                    let passed = end.min(pass as usize);
                    pass -= passed as u32;
                    line.clear();
                    charset::decode(group.page, &data[passed..end], &mut line);
                    flow.give(&line, out)?;
                }
                step = end;
            }
        }
        at += step as u64;
    }
    flow.end(out)
}

// The control word that starts `data`, its number, and how long both are,
// with the space that ends them.
fn control(data: &[u8]) -> (&[u8], Option<i32>, usize) {
    let many = |from: usize, most: usize, of: fn(&u8) -> bool| {
        let rest = &data[from..data.len().min(from + most)];
        from + rest.iter().position(|b| !of(b)).unwrap_or(rest.len())
    };
    let word = many(0, 32, u8::is_ascii_alphabetic);
    let digits = word + usize::from(data.get(word) == Some(&b'-'));
    let end = many(digits, 10, u8::is_ascii_digit);
    let number = std::str::from_utf8(&data[word..end])
        .ok()
        .and_then(|n| n.parse().ok());
    let space = usize::from(data.get(end) == Some(&b' '));
    (&data[..word], number, end + space)
}

#[cfg(test)]
mod tests {
    use crate::documents::{Format, tests::read};

    fn text(body: &str) -> String {
        read(Format::Rtf, body.as_bytes()).1
    }

    #[test]
    fn rtf_text_is_what_is_shown() {
        assert_eq!(
            text(
                "{\\rtf1\\ansi\\ansicpg1252{\\fonttbl{\\f0\\fcharset0 Arial;}{\\f1\\fcharset204 Tahoma;}}\
                 {\\stylesheet{\\s0 Normal;}}{\\*\\generator None;}{\\info{\\title no}}\r\n\
                 \\pard\\f0 bud{\\b get\r\n} caf\\'e9 \\{x\\}\\par\\f1 \\'cf\\'f0\\'e8\\f0\\'e8\\tab \
                 \\u1055 ?\\u-10179\\'3f\\u-8704\\'3f\\u8217\\par{\\uc0\\u233}z\\emdash\\_\\~!\\cell\
                 {\\pict 0a0b}{\\field{\\*\\fldinst LINK}{\\fldrslt here}}\\bin4 {}}\\ a\\page end}after"
            ),
            "budget caf\u{e9} {x}\n\u{41f}\u{440}\u{438}\u{e8}\n\u{41f}\u{1f600}\u{2019}\n\
             \u{e9}z\u{2014}- !\nhere a\nend\n"
        );
    }

    #[test]
    fn notes_and_boxes_wait_for_the_end_of_the_paragraph() {
        assert_eq!(
            text(
                "{\\rtf1 wo{\\footnote\\pard under\\par it}rd{\\shp{\\*\\shpinst{\\sp{\\sv 1}}\
                 {\\shptxt in a box\\par}}{\\shprslt{\\*\\do no}}}s{\\*\\annotation said}{\\deleted \
                 gone}\\par next}"
            ),
            "words\nunder\nit\nin a box\nsaid\nnext\n"
        );
    }

    #[test]
    fn odd_rtf_is_read_to_its_end() {
        assert_eq!(
            text(&("{\\rtf1 ".to_string() + &"{".repeat(100_000) + "deep")),
            "deep\n"
        );
        let deep = "{".repeat(5000) + "x" + &"}".repeat(5000);
        assert_eq!(text(&format!("{{\\rtf1 {deep}y}}")), "xy\n");
        for odd in [
            "",
            "{\\rtf1",
            "{\\rtf1\\",
            "{\\rtf1\\'",
            "{\\rtf1\\'g",
            "{\\rtf1\\u99999999999\\bin99999999 x",
            "}}}",
            "{\\rtf1\\bin-5 \\uc-1\\u1\\f-9999\\ansicpg-1 }",
        ] {
            text(odd);
        }
        // Any page may be named, and a font without one.
        assert_eq!(text("{\\rtf1\\ansicpg65001 \\'c3\\'a9\\f7 x}"), "\u{e9}x\n");
    }
}
