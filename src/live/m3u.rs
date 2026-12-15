//! A playlist of television channels, the way a subscription hands them out: an extended M3U file.
//!
//! ```text
//! #EXTM3U url-tvg="http://provider.example/guide.xml.gz"
//! #EXTINF:-1 tvg-id="first" tvg-logo="http://provider.example/logos/1.png" group-title="News",First Channel
//! http://provider.example/key/1.m3u8
//! ```
//!
//! Nobody ever wrote this format down, so the files differ in a hundred small ways: quotes or none, commas inside
//! names, the group on a line of its own, a player's options between the two lines of a channel. The parser keeps
//! whatever it can read and leaves out only what is no channel at all: films and episodes a playlist offers on
//! demand, and addresses that are not web addresses.

use std::collections::HashMap;

/// The most channels taken from one playlist.
const MOST: usize = 50_000;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Playlist {
    /// The guides the playlist names for itself (`url-tvg`, `x-tvg-url`), in its order.
    pub guides: Vec<String>,
    pub channels: Vec<Entry>,
    /// Entries left out because they are films or episodes to watch on demand, not channels.
    pub on_demand: usize,
    /// Entries left out because their address is not a web address (`udp://`, a file, nothing at all).
    pub refused: usize,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Entry {
    /// What finds the channel again when the playlist is read anew: its id in the guide, else its name. No two
    /// channels of a playlist share one.
    pub key: String,
    pub name: String,
    /// `tvg-id`: what the guide calls the channel.
    pub guide_id: Option<String>,
    /// `tvg-name`: the channel's name as the guide spells it.
    pub guide_name: Option<String>,
    pub logo: Option<String>,
    pub group: Option<String>,
    pub number: Option<i64>,
    /// `tvg-shift`, in minutes: how far the guide's times are off for this channel.
    pub shift: i32,
    pub radio: bool,
    /// How many days back the provider keeps what the channel showed (`tvg-rec`, `catchup-days`); nought: none.
    pub archive: u32,
    pub url: String,
    /// What a player is told to call itself, and to say it came from, when it fetches the channel.
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
}

/// Why a file is no playlist.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum NotAPlaylist {
    /// A web page: an expired link, a sign-in form.
    WebPage,
    /// Nothing in it reads as a channel.
    Nothing,
}

impl NotAPlaylist {
    /// Said of what a link answered with.
    pub fn explain(self) -> &'static str {
        match self {
            NotAPlaylist::WebPage => "the link answered with a web page, not a playlist: it may have expired, or need signing in",
            NotAPlaylist::Nothing => "nothing at that link reads as a playlist of channels",
        }
    }

    /// Said of a file that was handed over.
    pub fn explain_file(self) -> &'static str {
        match self {
            NotAPlaylist::WebPage => "this file is a web page, not a playlist",
            NotAPlaylist::Nothing => "nothing in this file reads as a playlist of channels",
        }
    }
}

/// `key="value"` pairs up to a comma that stands outside them, and what follows that comma. Values may be quoted
/// (and then hold commas and spaces) or bare; keys come back in lower case with `_` as `-`.
fn attributes(text: &str) -> (HashMap<String, String>, &str) {
    let mut found = HashMap::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(',') {
            return (found, after);
        }
        // A key runs to its `=`. Without one before the next comma there are no more pairs.
        let end = rest.find(['=', ',']).unwrap_or(rest.len());
        if !rest[end..].starts_with('=') {
            return (found, rest[end..].strip_prefix(',').unwrap_or(""));
        }
        let key = rest[..end].trim().to_lowercase().replace('_', "-");
        let value = &rest[end + 1..];
        let (value, after) = match value.strip_prefix('"') {
            Some(quoted) => match quoted.find('"') {
                Some(close) => (&quoted[..close], &quoted[close + 1..]),
                // A quote that is never closed takes the line with it.
                None => (quoted, ""),
            },
            None => {
                let end = value.find([' ', '\t', ',']).unwrap_or(value.len());
                (&value[..end], &value[end..])
            }
        };
        if !key.is_empty() && !key.contains(char::is_whitespace) {
            found.entry(key).or_insert_with(|| value.trim().to_string());
        }
        rest = after;
    }
}

pub fn web_address(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && url.len() > 10 && !url.contains(char::is_whitespace)
}

/// Whether an address is a film or an episode kept at the provider, not a channel: a video file by its name, or one
/// of the folders such things are served from. Fetched like a channel it would arrive many times faster than it
/// plays, and be gone.
fn on_demand(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let path = path.split_once("://").map(|(_, rest)| rest).unwrap_or(path);
    let path = path.split_once('/').map(|(_, rest)| rest).unwrap_or("").to_ascii_lowercase();
    let file = path.rsplit('/').next().unwrap_or("");
    let ext = file.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    matches!(ext, "mp4" | "mkv" | "avi" | "mov" | "m4v" | "wmv" | "webm" | "mpg" | "mpeg" | "divx")
        || path.split('/').any(|part| matches!(part, "movie" | "movies" | "series" | "vod"))
}

/// `tvg-shift="3"`, `"-1.5"`: hours the guide is off by, kept in minutes.
fn shift_of(text: &str) -> Option<i32> {
    let hours: f64 = text.trim().replace(',', ".").parse().ok()?;
    (hours.abs() <= 24.0).then(|| (hours * 60.0).round() as i32)
}

fn some(text: Option<&str>) -> Option<String> {
    text.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string)
}

/// `http://host/1.ts|User-Agent=VLC&Referer=http://host/`: what a player is to send along, written after the address.
fn piped(url: &str) -> (&str, Option<String>, Option<String>) {
    let Some((address, options)) = url.split_once('|') else { return (url, None, None) };
    let (mut agent, mut referrer) = (None, None);
    for pair in options.split('&') {
        match pair.split_once('=').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim())) {
            Some((key, value)) if key == "user-agent" && !value.is_empty() => agent = Some(value.to_string()),
            Some((key, value)) if (key == "referer" || key == "referrer") && !value.is_empty() => referrer = Some(value.to_string()),
            _ => {}
        }
    }
    (address.trim(), agent, referrer)
}

/// Reads a playlist. Says why not when there is no channel in it.
pub fn parse(text: &str) -> Result<Playlist, NotAPlaylist> {
    let text = text.trim_start_matches('\u{feff}');
    let mut list = Playlist::default();
    let mut default_shift = 0;
    // What the lines before a channel's address have said about it.
    let mut pending: Option<Entry> = None;
    let mut keys: HashMap<String, usize> = HashMap::new();
    // Whether anything in the file is written the way playlists are: a channel's line before its address.
    let mut marked = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.get(..12).unwrap_or(line).to_ascii_lowercase();
        if lower.starts_with("#extm3u") {
            let (found, _) = attributes(&format!("{},", &line[7..]));
            for key in ["url-tvg", "x-tvg-url"] {
                for guide in found.get(key).map(|v| v.split([',', ';'])).into_iter().flatten() {
                    let guide = guide.trim().to_string();
                    if web_address(&guide) && !list.guides.contains(&guide) {
                        list.guides.push(guide);
                    }
                }
            }
            default_shift = found.get("tvg-shift").and_then(|s| shift_of(s)).unwrap_or(0);
        } else if lower.starts_with("#extinf:") {
            marked = true;
            // "-1 tvg-id=… ,Name": how long it lasts means nothing for a channel and is passed over.
            let rest = line[8..].trim_start();
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'));
            let (found, name) = attributes(rest);
            let pick = |keys: &[&str]| keys.iter().find_map(|k| some(found.get(*k).map(String::as_str)));
            let guide_name = pick(&["tvg-name"]);
            pending = Some(Entry {
                name: some(Some(name)).or_else(|| guide_name.clone()).unwrap_or_default(),
                guide_id: pick(&["tvg-id", "channel-id"]),
                guide_name,
                logo: pick(&["tvg-logo", "logo"]).filter(|l| web_address(l)),
                group: pick(&["group-title", "group", "tvg-group"]).and_then(|g| some(g.split(';').next())),
                number: pick(&["tvg-chno", "channel-number", "ch-number"]).and_then(|n| n.parse().ok()).filter(|n| *n >= 0),
                shift: pick(&["tvg-shift"]).and_then(|s| shift_of(&s)).unwrap_or(default_shift),
                radio: pick(&["radio"]).is_some_and(|r| r.eq_ignore_ascii_case("true") || r == "1"),
                archive: pick(&["tvg-rec", "catchup-days", "timeshift"]).and_then(|d| d.parse().ok()).filter(|d| *d <= 366).unwrap_or(0),
                ..Default::default()
            });
        } else if lower.starts_with("#extgrp:") {
            if let Some(entry) = pending.as_mut().filter(|e| e.group.is_none()) {
                entry.group = some(line[8..].split(';').next());
            }
        } else if lower.starts_with("#extvlcopt:") {
            if let (Some(entry), Some((key, value))) = (pending.as_mut(), line[11..].split_once('=')) {
                let value = some(Some(value));
                match key.trim().to_ascii_lowercase().as_str() {
                    "http-user-agent" => entry.user_agent = value,
                    "http-referrer" | "http-referer" => entry.referrer = value,
                    _ => {}
                }
            }
        } else if line.starts_with('#') {
            // Notes, and options for players this server is not.
        } else {
            // An address: the channel the lines before it described, or one with nothing said about it.
            let mut entry = pending.take().unwrap_or_default();
            let (address, agent, referrer) = piped(line);
            if !web_address(address) {
                list.refused += 1;
                continue;
            }
            if on_demand(address) {
                list.on_demand += 1;
                continue;
            }
            if list.channels.len() >= MOST {
                continue;
            }
            entry.url = address.to_string();
            entry.user_agent = agent.or(entry.user_agent);
            entry.referrer = referrer.or(entry.referrer);
            if entry.name.is_empty() {
                entry.name = format!("Channel {}", list.channels.len() + 1);
            }
            // Two channels may share a name or an id in the guide (a channel in two qualities): the second is "name #2".
            let base = entry.guide_id.clone().unwrap_or_else(|| entry.name.clone()).to_lowercase();
            let nth = keys.entry(base.clone()).or_insert(0);
            *nth += 1;
            entry.key = if *nth == 1 { base } else { format!("{base} #{nth}") };
            list.channels.push(entry);
        }
    }
    // Lines that are neither channels nor a playlist's own markings: this is some other kind of file.
    if list.channels.is_empty() && list.on_demand == 0 && !marked {
        let start: String = text.trim_start().chars().take(200).collect::<String>().to_ascii_lowercase();
        let page = start.starts_with("<!doctype") || start.starts_with("<html") || start.contains("<head") || start.contains("<body");
        return Err(if page { NotAPlaylist::WebPage } else { NotAPlaylist::Nothing });
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYLIST: &str = "\u{feff}#EXTM3U url-tvg=\"http://tv.example/guide.xml.gz, https://other.example/epg.xml\" tvg-shift=3\r\n\
        #EXTINF:-1 tvg-id=\"first\" tvg-name=\"Первый канал\" tvg-logo=\"http://tv.example/logos/1.png\" group-title=\"Эфирные;HD\" tvg-chno=\"1\",Первый канал HD\r\n\
        http://tv.example/key123/1.m3u8\r\n\
        \r\n\
        #EXTINF:-1 tvg-id=first group-title=News,First, in English\r\n\
        #EXTVLCOPT:http-user-agent=Player/1.0\r\n\
        #EXTVLCOPT:http-referrer=http://tv.example/\r\n\
        http://tv.example/key123/2.ts\r\n\
        #EXTINF:0,Bare name\r\n\
        #EXTGRP:Music\r\n\
        https://tv.example/key123/3\r\n\
        #EXTINF:-1 radio=\"true\" tvg-shift=\"-1.5\" tvg-logo=\"logos/local.png\",Radio One\r\n\
        http://tv.example/radio/one|User-Agent=Other/2&Referer=http://tv.example/r\r\n";

    #[test]
    fn a_playlist_is_read_with_everything_it_says_about_its_channels() {
        let list = parse(PLAYLIST).unwrap();
        assert_eq!(list.guides, ["http://tv.example/guide.xml.gz", "https://other.example/epg.xml"]);
        assert_eq!((list.channels.len(), list.on_demand, list.refused), (4, 0, 0));
        let first = &list.channels[0];
        assert_eq!(
            (first.name.as_str(), first.key.as_str(), first.url.as_str()),
            ("Первый канал HD", "first", "http://tv.example/key123/1.m3u8")
        );
        assert_eq!((first.guide_id.as_deref(), first.guide_name.as_deref()), (Some("first"), Some("Первый канал")));
        assert_eq!(
            (first.logo.as_deref(), first.group.as_deref(), first.number),
            (Some("http://tv.example/logos/1.png"), Some("Эфирные"), Some(1))
        );
        // What the playlist says of every channel holds for one that says nothing itself.
        assert_eq!((first.shift, first.radio), (180, false));
        // Values without quotes, a comma in the name, and a second channel under the same id in the guide.
        let second = &list.channels[1];
        assert_eq!((second.name.as_str(), second.key.as_str(), second.group.as_deref()), ("First, in English", "first #2", Some("News")));
        assert_eq!((second.user_agent.as_deref(), second.referrer.as_deref()), (Some("Player/1.0"), Some("http://tv.example/")));
        // A channel with nothing but a name is known by it; its group came on a line of its own.
        let third = &list.channels[2];
        assert_eq!(
            (third.name.as_str(), third.key.as_str(), third.group.as_deref(), third.guide_id.as_deref()),
            ("Bare name", "bare name", Some("Music"), None)
        );
        assert_eq!((third.user_agent.as_deref(), third.logo.as_deref()), (None, None));
        // Options after the address, a shift of its own, and a logo that is no web address is none.
        let radio = &list.channels[3];
        assert_eq!((radio.url.as_str(), radio.radio, radio.shift, radio.logo.as_deref()), ("http://tv.example/radio/one", true, -90, None));
        assert_eq!((radio.user_agent.as_deref(), radio.referrer.as_deref()), (Some("Other/2"), Some("http://tv.example/r")));
    }

    #[test]
    fn what_is_no_channel_is_left_out_and_counted() {
        let list = parse(
            "#EXTM3U\n\
             #EXTINF:-1 group-title=\"Films\",A film\nhttp://tv.example/movie/key/100.mkv\n\
             #EXTINF:-1,An episode\nhttp://tv.example/series/key/7.mp4?token=1\n\
             #EXTINF:5400,Another film\nhttp://tv.example/files/film.AVI\n\
             #EXTINF:-1,Multicast\nudp://@239.0.0.1:1234\n\
             #EXTINF:-1,A file\nfile:///etc/passwd\n\
             #EXTINF:-1,A path\n../secret.ts\n\
             #EXTINF:-1,Live\nhttp://tv.example/live/key/1.ts\n\
             #EXTINF:-1,Live too\nhttp://tv.example/play/movie.m3u8\n",
        )
        .unwrap();
        assert_eq!((list.on_demand, list.refused), (3, 3));
        assert_eq!(list.channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Live", "Live too"]);
        // What was said about an entry that is left out does not stick to the next one.
        assert_eq!(list.channels[0].group, None);
        // A playlist of nothing but films is a playlist all the same: it has no channels, and says so by its counts.
        let films = parse("#EXTM3U\n#EXTINF:-1,Film\nhttp://tv.example/movie/1.mp4\n").unwrap();
        assert_eq!((films.channels.len(), films.on_demand), (0, 1));
    }

    #[test]
    fn sloppy_playlists_are_read_as_far_as_they_go() {
        // No header, no names, keys spelled another way, a quote left open, and a pair with nothing after it.
        let list = parse(
            "http://tv.example/1\n\
             #EXTINF:-1 TVG_ID=\"a\" Group_Title=\"G\" logo=\"https://tv.example/a.png\" ,  Spaced  \nhttp://tv.example/2\n\
             #EXTINF:-1 tvg-name=\"Only the guide's name\",\nhttp://tv.example/3\n\
             #EXTINF:-1 tvg-id=\"open,Lost\nhttp://tv.example/4\n\
             #EXTINF:-1 tvg-chno=abc tvg-shift=99\nhttp://tv.example/5\n\
             #EXTINF:-1,E=mc2, the channel\nhttp://tv.example/6\n",
        )
        .unwrap();
        let names: Vec<&str> = list.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Channel 1", "Spaced", "Only the guide's name", "Channel 4", "Channel 5", "E=mc2, the channel"]);
        let spaced = &list.channels[1];
        assert_eq!(
            (spaced.guide_id.as_deref(), spaced.group.as_deref(), spaced.logo.as_deref()),
            (Some("a"), Some("G"), Some("https://tv.example/a.png"))
        );
        assert_eq!(list.channels[3].guide_id.as_deref(), Some("open,Lost"));
        assert_eq!((list.channels[4].number, list.channels[4].shift), (None, 0));
        // Channels of one name are told apart by their place.
        let twins = parse("#EXTINF:-1,Same\nhttp://tv.example/1\n#EXTINF:-1,same\nhttp://tv.example/2\n").unwrap();
        assert_eq!(twins.channels.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["same", "same #2"]);
    }

    #[test]
    fn a_playlist_with_groups_on_their_own_lines_and_nothing_else_said() {
        // The shape a large provider hands out: no ids for the guide, no logos, the group after the name, and how
        // many days of each channel it keeps.
        let list = parse(
            "#EXTM3U url-tvg=\"http://guide.example/epg.xml.gz\"\r\n\
             #EXTINF:0 tvg-rec=\"0\",Первый канал UHD\r\n#EXTGRP:4K\r\nhttp://a1b2.tv.example/iptv/KEY/101/index.m3u8\r\n\
             #EXTINF:0 tvg-rec=\"7\",НТВ Стиль жизни\r\n#EXTGRP:другие\r\nhttp://a1b2.tv.example/iptv/KEY/2205/index.m3u8\r\n\
             #EXTINF:0 tvg-rec=\"3\",Sky Sports News HD 50 UK\r\n#EXTGRP:спорт\r\nhttp://a1b2.tv.example/iptv/KEY/31/index.m3u8\r\n\
             #EXTINF:0 tvg-rec=\"0\",Живи!\r\n#EXTGRP:другие\r\nhttp://a1b2.tv.example/iptv/KEY/7/index.m3u8\r\n\
             #EXTINF:0 tvg-rec=\"0\",Живи!\r\n#EXTGRP:HD\r\nhttp://a1b2.tv.example/iptv/KEY/8/index.m3u8\r\n",
        )
        .unwrap();
        assert_eq!((list.channels.len(), list.on_demand, list.refused), (5, 0, 0));
        assert_eq!(list.guides, ["http://guide.example/epg.xml.gz"]);
        let told: Vec<(&str, Option<&str>, u32)> = list.channels.iter().map(|c| (c.name.as_str(), c.group.as_deref(), c.archive)).collect();
        assert_eq!(
            told[..3],
            [("Первый канал UHD", Some("4K"), 0), ("НТВ Стиль жизни", Some("другие"), 7), ("Sky Sports News HD 50 UK", Some("спорт"), 3)]
        );
        assert!(list.channels.iter().all(|c| c.guide_id.is_none() && c.logo.is_none() && c.url.ends_with("/index.m3u8")));
        // Two channels of one name, in two groups: both are kept, and told apart.
        assert_eq!(
            (list.channels[3].key.as_str(), list.channels[4].key.as_str(), list.channels[4].group.as_deref()),
            ("живи!", "живи! #2", Some("HD"))
        );
    }

    #[test]
    fn what_is_not_a_playlist_says_so() {
        assert_eq!(parse("<!DOCTYPE html><html><body>Your subscription has expired</body></html>"), Err(NotAPlaylist::WebPage));
        assert_eq!(parse("  <html><head><title>Sign in</title>"), Err(NotAPlaylist::WebPage));
        assert_eq!(parse(""), Err(NotAPlaylist::Nothing));
        assert_eq!(parse("#EXTM3U\n"), Err(NotAPlaylist::Nothing));
        assert_eq!(parse("{\"error\": \"invalid token\"}"), Err(NotAPlaylist::Nothing));
        assert_eq!(parse("Доступ закрыт\nОплатите подписку\n"), Err(NotAPlaylist::Nothing));
        // A playlist whose every address is of a kind that is not fetched is a playlist still: it says how many.
        assert_eq!(parse("#EXTM3U\n#EXTINF:-1,One\nudp://@239.0.0.1:1234\n").map(|l| (l.channels.len(), l.refused)), Ok((0, 1)));
        assert!(NotAPlaylist::WebPage.explain().contains("web page") && NotAPlaylist::Nothing.explain().contains("playlist"));
    }

    #[test]
    fn films_and_channels_are_told_apart_by_their_address() {
        for film in
            ["http://h/movie/u/p/1.mkv", "http://h/a/b.mp4", "http://h/series/u/p/2.ts", "https://h:8080/vod/x", "http://h/x.MP4?t=1#frag"]
        {
            assert!(on_demand(film), "{film}");
        }
        for channel in [
            "http://h/live/u/p/1.ts",
            "http://h/1.m3u8",
            "http://h/1",
            "http://movie.example/1.ts",
            "http://h/stream.mpd",
            "http://h/x?file=a.mp4",
        ] {
            assert!(!on_demand(channel), "{channel}");
        }
        assert!(web_address("HTTPS://tv.example/1") && web_address("http://1.2.3.4/a"));
        assert!(!web_address("http://") && !web_address("rtmp://tv.example/live") && !web_address("http://tv.example/a b"));
    }
}
