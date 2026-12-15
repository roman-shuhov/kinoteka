//! A television guide in XMLTV: which channels there are, and what each shows when.
//!
//! ```text
//! <tv>
//!   <channel id="first"><display-name>First Channel</display-name><icon src="http://…/1.png"/></channel>
//!   <programme start="20261214180000 +0300" stop="20261214183000 +0300" channel="first">
//!     <title lang="en">Evening News</title><desc>What happened today.</desc><category>News</category>
//!   </programme>
//! </tv>
//! ```
//!
//! A guide for a few thousand channels over a week is hundreds of megabytes of this, usually gzipped. It is read as
//! it arrives and never held whole: each channel and programme is handed on the moment it is complete, and whoever
//! takes them keeps only what a playlist's channels need.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::io::{BufRead, BufReader, Read};

/// The longest a title and a description are kept.
const TITLE: usize = 300;
const TEXT: usize = 600;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct GuideChannel {
    pub id: String,
    /// Every name the guide gives it, the first one first.
    pub names: Vec<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Programme {
    /// The guide's id of the channel.
    pub channel: String,
    pub start: i64,
    /// Nought where the guide does not say: it ends when the next one starts.
    pub stop: i64,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Channel(GuideChannel),
    Programme(Programme),
}

/// How much of a guide was read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub channels: usize,
    pub programmes: usize,
    /// The guide broke off or stopped making sense part way: what came before it was taken.
    pub cut_short: bool,
}

/// A moment as XMLTV writes it: `20261214180000 +0300`. Without a zone it is UTC; seconds and minutes may be missing.
pub fn time(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if !(8..=14).contains(&digits) || digits % 2 != 0 {
        return None;
    }
    let d = format!("{:0<14}", &text[..digits]);
    let zone = text[digits..].trim();
    let zone = match zone.as_bytes().first() {
        Some(b'+' | b'-') if zone.len() >= 5 && zone[1..5].bytes().all(|b| b.is_ascii_digit()) => &zone[..5],
        _ => "+0000",
    };
    crate::util::parse_datetime(&format!("{}-{}-{}T{}:{}:{}{zone}", &d[..4], &d[4..6], &d[6..8], &d[8..10], &d[10..12], &d[12..14]))
}

fn attribute(e: &BytesStart, name: &[u8]) -> Option<String> {
    let found = e.attributes().with_checks(false).flatten().find(|a| a.key.as_ref() == name)?;
    let value = found.unescape_value().map(|v| v.into_owned()).unwrap_or_else(|_| String::from_utf8_lossy(&found.value).into_owned());
    Some(value.trim().to_string()).filter(|v| !v.is_empty())
}

/// Text as it is kept: one line of it, no longer than `most` letters.
fn kept(text: &str, most: usize) -> Option<String> {
    let mut out = String::with_capacity(text.len().min(most * 2));
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() > most {
            let cut = out.char_indices().nth(most).map(|(i, _)| i).unwrap_or(out.len());
            out.truncate(cut);
            out.push('…');
            break;
        }
    }
    Some(out).filter(|o| !o.is_empty())
}

/// Reads a guide, handing each channel and programme to `each` as it is complete; `each` says whether to go on.
/// A guide that breaks off part way is taken as far as it went. Says why not when it is no guide at all.
pub fn read(input: impl BufRead, mut each: impl FnMut(Item) -> bool) -> Result<Summary, &'static str> {
    let mut reader = Reader::from_reader(input);
    reader.config_mut().check_end_names = false;
    let (mut buf, mut text) = (Vec::with_capacity(4096), String::new());
    let mut done = Summary::default();
    let mut root_seen = false;
    let mut channel: Option<GuideChannel> = None;
    let mut programme: Option<Programme> = None;
    // Whether the text of the element just opened is wanted.
    let mut wanted = false;
    loop {
        buf.clear();
        let event = match reader.read_event_into(&mut buf) {
            Ok(event) => event,
            Err(_) => {
                done.cut_short = true;
                break;
            }
        };
        // `<icon src="…"/>`: an element with nothing inside it is never closed.
        let childless = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let name = e.name();
                let name = name.as_ref();
                if !root_seen {
                    if name != b"tv" {
                        return Err("the guide is not in XMLTV: it does not start with <tv>");
                    }
                    root_seen = true;
                    continue;
                }
                text.clear();
                wanted = false;
                match name {
                    b"channel" => channel = attribute(&e, b"id").map(|id| GuideChannel { id, ..Default::default() }),
                    b"programme" => {
                        programme = match (attribute(&e, b"channel"), attribute(&e, b"start").and_then(|t| time(&t))) {
                            (Some(channel), Some(start)) => {
                                let stop = attribute(&e, b"stop").and_then(|t| time(&t)).filter(|stop| *stop > start).unwrap_or(0);
                                Some(Programme { channel, start, stop, ..Default::default() })
                            }
                            _ => None,
                        }
                    }
                    b"icon" => {
                        let src = attribute(&e, b"src").filter(|s| s.starts_with("http://") || s.starts_with("https://"));
                        if let Some(c) = channel.as_mut() {
                            c.icon = c.icon.take().or(src);
                        } else if let Some(p) = programme.as_mut() {
                            p.icon = p.icon.take().or(src);
                        }
                    }
                    b"display-name" => wanted = channel.is_some(),
                    b"title" | b"sub-title" | b"desc" | b"category" => wanted = programme.is_some(),
                    _ => {}
                }
                if childless {
                    wanted = false;
                    match name {
                        b"channel" => channel = None,
                        b"programme" => programme = None,
                        _ => {}
                    }
                }
            }
            Event::Text(t) if wanted => match t.unescape() {
                Ok(s) => text.push_str(&s),
                Err(_) => text.push_str(&String::from_utf8_lossy(&t)),
            },
            Event::CData(t) if wanted => text.push_str(&String::from_utf8_lossy(&t)),
            Event::End(e) => {
                let name = e.name();
                match name.as_ref() {
                    b"display-name" => {
                        if let (Some(c), Some(name)) = (channel.as_mut(), kept(&text, TITLE)) {
                            c.names.push(name);
                        }
                    }
                    // The first of each is taken: a guide in several languages names its own first.
                    b"title" | b"sub-title" | b"desc" | b"category" => {
                        if let Some(p) = programme.as_mut() {
                            match name.as_ref() {
                                b"title" if p.title.is_empty() => p.title = kept(&text, TITLE).unwrap_or_default(),
                                b"sub-title" if p.subtitle.is_none() => p.subtitle = kept(&text, TITLE),
                                b"desc" if p.description.is_none() => p.description = kept(&text, TEXT),
                                b"category" if p.category.is_none() => p.category = kept(&text, TITLE),
                                _ => {}
                            }
                        }
                    }
                    b"channel" => {
                        if let Some(c) = channel.take() {
                            done.channels += 1;
                            if !each(Item::Channel(c)) {
                                return Ok(done);
                            }
                        }
                    }
                    b"programme" => {
                        if let Some(p) = programme.take().filter(|p| !p.title.is_empty()) {
                            done.programmes += 1;
                            if !each(Item::Programme(p)) {
                                return Ok(done);
                            }
                        }
                    }
                    _ => {}
                }
                text.clear();
                wanted = false;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !root_seen {
        return Err("the guide's link answered with something that is not a guide");
    }
    Ok(done)
}

/// A reader that turns text in another encoding into UTF-8 as it is read.
struct Recode<R> {
    inner: R,
    decoder: encoding_rs::Decoder,
    out: Vec<u8>,
    at: usize,
    ended: bool,
}

impl<R: Read> Read for Recode<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.out.len() && !self.ended {
            let mut raw = [0u8; 16 * 1024];
            let n = self.inner.read(&mut raw)?;
            self.ended = n == 0;
            let mut decoded = String::with_capacity(self.decoder.max_utf8_buffer_length(n).unwrap_or(n * 3 + 16));
            let _ = self.decoder.decode_to_string(&raw[..n], &mut decoded, self.ended);
            self.out = decoded.into_bytes();
            self.at = 0;
        }
        let n = buf.len().min(self.out.len() - self.at);
        buf[..n].copy_from_slice(&self.out[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The encoding an XML file says it is in: `<?xml version="1.0" encoding="windows-1251"?>`.
fn declared_encoding(head: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let head = &head[..head.len().min(200)];
    let end = head.windows(2).position(|w| w == b"?>")?;
    let declaration = String::from_utf8_lossy(&head[..end]).to_ascii_lowercase();
    let label = declaration.split_once("encoding")?.1.trim_start().strip_prefix('=')?.trim_start();
    let quote = label.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    encoding_rs::Encoding::for_label(label[1..].split(quote).next()?.trim().as_bytes())
}

/// Makes a guide readable as it comes off the network: gzip is unpacked (told by how the file starts, whatever its
/// name), and text that says it is in another encoding than UTF-8 is turned into it.
pub fn open(input: impl Read + 'static) -> Result<Box<dyn BufRead>, &'static str> {
    const BROKE: &str = "the guide could not be read: the connection broke off";
    let mut raw = BufReader::with_capacity(64 * 1024, input);
    let start = raw.fill_buf().map_err(|_| BROKE)?;
    if start.starts_with(b"PK\x03\x04") {
        return Err("the guide is a zip archive, which is not read: give the link to its .xml or .xml.gz instead");
    }
    let mut plain: Box<dyn BufRead> = if start.starts_with(&[0x1f, 0x8b]) {
        Box::new(BufReader::with_capacity(64 * 1024, flate2::read::MultiGzDecoder::new(raw)))
    } else {
        Box::new(raw)
    };
    let encoding = declared_encoding(plain.fill_buf().map_err(|_| "the guide could not be unpacked: it is not the gzip it starts as")?);
    Ok(match encoding {
        Some(encoding) if encoding != encoding_rs::UTF_8 => {
            Box::new(BufReader::new(Recode { inner: plain, decoder: encoding.new_decoder(), out: Vec::new(), at: 0, ended: false }))
        }
        _ => plain,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUIDE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE tv SYSTEM "xmltv.dtd">
<tv generator-info-name="test">
  <channel id="first">
    <display-name lang="ru">Первый канал</display-name>
    <display-name lang="en">First &amp; Only</display-name>
    <icon src="http://tv.example/logos/first.png"/>
    <icon src="http://tv.example/logos/second-choice.png"/>
  </channel>
  <channel id="news"><display-name>News 24</display-name><icon src="logos/local.png"/></channel>
  <channel><display-name>No id</display-name></channel>
  <programme start="20261214180000 +0300" stop="20261214183000 +0300" channel="first">
    <title lang="ru">Вечерние   новости</title>
    <title lang="en">Evening News</title>
    <sub-title>Выпуск 5</sub-title>
    <desc lang="ru">Что случилось
       за день.</desc>
    <category>Новости</category>
    <category>Информация</category>
    <icon src="https://tv.example/shots/news.jpg"/>
    <rating><value>12+</value></rating>
  </programme>
  <programme start="20261214183000 +0300" channel="first"><title><![CDATA[Кино <в> эфире]]></title></programme>
  <programme start="202612141200" stop="202612141300" channel="news"><title>Noon &lt;live&gt;</title></programme>
  <programme start="20261214150000 +0300" stop="20261214140000 +0300" channel="news"><title>Ends before it starts</title></programme>
  <programme start="soon" stop="20261214140000" channel="news"><title>No start</title></programme>
  <programme start="20261214150000" stop="20261214160000"><title>No channel</title></programme>
  <programme start="20261214150000" stop="20261214160000" channel="news"><desc>No title</desc></programme>
</tv>"#;

    fn all(xml: &[u8]) -> (Vec<GuideChannel>, Vec<Programme>, Result<Summary, &'static str>) {
        let (mut channels, mut programmes) = (Vec::new(), Vec::new());
        let read = read(xml, |item| {
            match item {
                Item::Channel(c) => channels.push(c),
                Item::Programme(p) => programmes.push(p),
            }
            true
        });
        (channels, programmes, read)
    }

    #[test]
    fn times_are_read_with_their_zone() {
        // 18:00 in Moscow is 15:00 UTC.
        assert_eq!(time("20261214180000 +0300"), Some(1_797_260_400));
        assert_eq!(time("20261214180000+0300"), Some(1_797_260_400));
        assert_eq!(time("20261214100000 -0500"), Some(1_797_260_400));
        // Without a zone, or with one that is only a name, it is UTC; minutes and seconds may be left out.
        assert_eq!(time("20261214150000"), Some(1_797_260_400));
        assert_eq!(time(" 20261214150000 UTC "), Some(1_797_260_400));
        assert_eq!(time("202612141500"), Some(1_797_260_400));
        assert_eq!(time("20261214"), Some(1_797_206_400));
        for bad in ["", "soon", "2026", "2026121", "20261399000000", "202612141800000 +0300"] {
            assert_eq!(time(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_guide_is_read_channel_by_channel_and_programme_by_programme() {
        let (channels, programmes, read) = all(GUIDE.as_bytes());
        assert_eq!(read, Ok(Summary { channels: 2, programmes: 4, cut_short: false }));
        assert_eq!(channels[0].id, "first");
        assert_eq!(channels[0].names, ["Первый канал", "First & Only"]);
        assert_eq!(channels[0].icon.as_deref(), Some("http://tv.example/logos/first.png"));
        // An icon that is no web address is none.
        assert_eq!((channels[1].id.as_str(), channels[1].icon.as_deref()), ("news", None));

        let news = &programmes[0];
        assert_eq!((news.channel.as_str(), news.start, news.stop), ("first", 1_797_260_400, 1_797_262_200));
        // The first title, description and category are taken, each on one line.
        assert_eq!((news.title.as_str(), news.subtitle.as_deref()), ("Вечерние новости", Some("Выпуск 5")));
        assert_eq!((news.description.as_deref(), news.category.as_deref()), (Some("Что случилось за день."), Some("Новости")));
        assert_eq!(news.icon.as_deref(), Some("https://tv.example/shots/news.jpg"));
        // No end is nought, for whoever keeps the guide to fill in; text may be written either way XML has.
        assert_eq!((programmes[1].title.as_str(), programmes[1].stop), ("Кино <в> эфире", 0));
        assert_eq!((programmes[2].title.as_str(), programmes[2].start, programmes[2].stop), ("Noon <live>", 1_797_249_600, 1_797_253_200));
        // An end before the start is no end either; without a start, a channel or a title there is no programme.
        assert_eq!((programmes[3].title.as_str(), programmes[3].stop), ("Ends before it starts", 0));
        assert!(programmes.iter().all(|p| !["No start", "No channel", ""].contains(&p.title.as_str())));
    }

    #[test]
    fn a_guide_that_breaks_off_is_taken_as_far_as_it_went() {
        let cut = &GUIDE[..GUIDE.find("<programme start=\"202612141200\"").unwrap() + 40];
        let (channels, programmes, read) = all(cut.as_bytes());
        assert_eq!((channels.len(), programmes.len()), (2, 2));
        assert_eq!(read.map(|r| (r.programmes, r.cut_short)), Ok((2, true)));
        // Whoever takes the guide may stop it early.
        let mut seen = 0;
        let read = super::read(GUIDE.as_bytes(), |_| {
            seen += 1;
            seen < 3
        });
        assert_eq!((seen, read.map(|r| r.programmes)), (3, Ok(1)));
    }

    #[test]
    fn what_is_no_guide_says_so() {
        assert!(all(b"<html><body>Not found</body></html>").2.unwrap_err().contains("XMLTV"));
        assert!(all(b"").2.unwrap_err().contains("not a guide"));
        assert!(all(b"#EXTM3U\n#EXTINF:-1,Channel\nhttp://tv.example/1\n").2.is_err());
        assert_eq!(all(b"<tv></tv>").2, Ok(Summary::default()));
    }

    #[test]
    fn long_texts_are_cut_and_kept_on_one_line() {
        assert_eq!(kept("  a\n  b\tc  ", 10).as_deref(), Some("a b c"));
        assert_eq!(kept("   ", 10), None);
        let long = kept(&"слово ".repeat(400), 20).unwrap();
        assert_eq!(long.chars().count(), 21);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn gzip_and_other_encodings_are_read_as_they_come() {
        use std::io::Write;
        let through = |bytes: Vec<u8>| -> Vec<Programme> {
            let (mut programmes, input) = (Vec::new(), open(std::io::Cursor::new(bytes)).unwrap());
            read(input, |item| {
                if let Item::Programme(p) = item {
                    programmes.push(p);
                }
                true
            })
            .unwrap();
            programmes
        };
        assert_eq!(through(GUIDE.as_bytes().to_vec()).len(), 4);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(GUIDE.as_bytes()).unwrap();
        assert_eq!(through(gz.finish().unwrap())[0].title, "Вечерние новости");

        // A guide in Windows-1251 that says so, many times longer than one read.
        let mut legacy = String::from("<?xml version='1.0' encoding='windows-1251'?>\n<tv>\n");
        for n in 0..3000 {
            legacy.push_str(&format!(
                "<programme start=\"20261214{:02}0000\" channel=\"c{n}\"><title>Передача № {n}</title></programme>\n",
                n % 24
            ));
        }
        legacy.push_str("</tv>");
        let (bytes, _, lossy) = encoding_rs::WINDOWS_1251.encode(&legacy);
        assert!(!lossy && std::str::from_utf8(&bytes).is_err());
        let read = through(bytes.into_owned());
        assert_eq!((read.len(), read[2999].title.as_str(), read[2999].channel.as_str()), (3000, "Передача № 2999", "c2999"));

        assert_eq!(declared_encoding(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><tv>"), Some(encoding_rs::UTF_8));
        assert_eq!(declared_encoding(b"<?xml version=\"1.0\"?><tv>"), None);
        assert_eq!(declared_encoding(b"<tv>"), None);
        assert!(open(std::io::Cursor::new(b"PK\x03\x04rest".to_vec())).err().unwrap().contains("zip"));
        // A file that starts as gzip and is not: said in plain words, not passed on as a guide.
        assert!(open(std::io::Cursor::new(vec![0x1f, 0x8b, 1, 2, 3, 4])).err().unwrap().contains("gzip"));
    }
}
