//! Russian names written in Latin letters, as files often are ("Tainaya zhizn` domashnih zhyvotnyh"): telling one,
//! writing it back as Russian spells it ("Тайная жизнь домашних животных") to search TMDB under, and comparing a name
//! in one alphabet with a name in the other.
//!
//! People spell Russian in Latin letters in many ways (я as `ya`, `ja` or `ia`; х as `kh`, `h` or `x`; ь as `'`, `` ` ``
//! or nothing), so a name written back is a guess, good enough for TMDB to find the film by. Whether a film TMDB
//! answers with is the one meant is told by [`skeleton`], which leaves out what the spellings disagree on.

/// Small English words: a title with one of them is English, whatever else it has.
const ENGLISH: &[&str] = &[
    "the", "of", "and", "a", "an", "in", "on", "at", "to", "for", "with", "from", "by", "my", "your", "his", "her", "our", "their", "is",
    "are", "was", "be", "you", "we", "it", "its", "this", "that", "me", "who", "what", "how", "not", "no",
];

/// Whether a name may be Russian spelled in Latin letters: Latin letters with no accents (which other languages
/// have), and none of the small English words an English title has. Nothing in Latin letters says more than that:
/// "Moskva slezam ne verit" has no letter English lacks. So a name like this is looked up as Russian only when
/// TMDB found nothing under it as it is, and an answer is taken only when it spells the same name.
pub fn may_be_russian(name: &str) -> bool {
    let letters = name.chars().filter(|c| c.is_alphabetic());
    let mut any = false;
    for c in letters {
        if !c.is_ascii_alphabetic() {
            return false;
        }
        any = true;
    }
    if !any {
        return false;
    }
    let lower = name.to_lowercase();
    !lower.split(|c: char| !c.is_ascii_alphabetic()).any(|w| ENGLISH.contains(&w))
}

fn latin_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

/// One word spelled in Latin letters, written in Cyrillic.
fn word_to_cyrillic(word: &[char]) -> String {
    let mut out = String::new();
    let at = |i: usize| word.get(i).copied();
    let starts = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| at(i + k) == Some(c));
    let ends_after = |i: usize| at(i).is_none_or(|c| !c.is_ascii_alphabetic());
    let mut i = 0;
    while i < word.len() {
        let c = word[i];
        let prev = if i == 0 { None } else { Some(word[i - 1]) };
        // Longest groups first.
        let groups: &[(&str, &str)] = &[
            ("shch", "щ"),
            ("sch", "щ"),
            ("zh", "ж"),
            ("kh", "х"),
            ("ch", "ч"),
            ("sh", "ш"),
            ("ts", "ц"),
            ("tz", "ц"),
            ("yu", "ю"),
            ("ju", "ю"),
            ("ya", "я"),
            ("ja", "я"),
            ("yo", "ё"),
            ("jo", "ё"),
            ("ye", "е"),
            ("je", "е"),
        ];
        // The endings -ий, -ый, -ой, -ей, -ай.
        let endings: &[(&str, &str)] = &[
            ("iy", "ий"),
            ("ij", "ий"),
            ("yy", "ый"),
            ("yj", "ый"),
            ("oy", "ой"),
            ("oj", "ой"),
            ("ey", "ей"),
            ("ej", "ей"),
            ("ay", "ай"),
            ("aj", "ай"),
        ];
        if let Some((latin, cyr)) = endings.iter().find(|(l, _)| starts(i, l) && ends_after(i + l.len())) {
            out.push_str(cyr);
            i += latin.len();
            continue;
        }
        if let Some((latin, cyr)) = groups.iter().find(|(l, _)| starts(i, l)) {
            out.push_str(cyr);
            i += latin.len();
            continue;
        }
        let next = at(i + 1);
        let s = match c {
            'a' => "а",
            'b' => "б",
            'v' | 'w' => "в",
            'g' => "г",
            'd' => "д",
            // Э at the start of a word ("Eto"), е elsewhere.
            'e' => {
                if prev.is_none() {
                    "э"
                } else {
                    "е"
                }
            }
            'z' => "з",
            // Й between a vowel and what is not one ("Tainaya"); и otherwise.
            'i' => {
                if prev.is_some_and(latin_vowel) && next.is_none_or(|n| !latin_vowel(n)) {
                    "й"
                } else {
                    "и"
                }
            }
            'y' => {
                if prev.is_some_and(latin_vowel) {
                    "й"
                } else {
                    "ы"
                }
            }
            'j' => "й",
            'k' | 'q' => "к",
            'l' => "л",
            'm' => "м",
            'n' => "н",
            'o' => "о",
            'p' => "п",
            'r' => "р",
            's' => "с",
            't' => "т",
            'u' => "у",
            'f' => "ф",
            'h' => "х",
            'c' => "ц",
            'x' => "кс",
            // A mark for ь after a consonant.
            '`' | '\'' | '’' => {
                if prev.is_some_and(|p| p.is_ascii_alphabetic() && !latin_vowel(p)) {
                    "ь"
                } else {
                    ""
                }
            }
            other => {
                out.push(other);
                ""
            }
        };
        out.push_str(s);
        i += 1;
    }
    // Russian spelling: жи, ши, ча, щу… whatever the Latin letters said.
    for (wrong, right) in [
        ("жы", "жи"),
        ("шы", "ши"),
        ("чы", "чи"),
        ("щы", "щи"),
        ("кы", "ки"),
        ("гы", "ги"),
        ("хы", "хи"),
        ("чя", "ча"),
        ("щя", "ща"),
        ("жя", "жа"),
        ("шя", "ша"),
        ("чю", "чу"),
        ("щю", "щу"),
        ("жю", "жу"),
        ("шю", "шу"),
        ("ё", "е"),
    ] {
        out = out.replace(wrong, right);
    }
    out
}

/// The name written back in Cyrillic, as Russian spells it: "Tainaya zhizn` domashnih zhyvotnyh" →
/// "Тайная жизнь домашних животных". What is not a letter (spaces, digits, dashes) stays as it is.
pub fn to_cyrillic(name: &str) -> String {
    let lower: Vec<char> = name.trim().to_lowercase().chars().collect();
    let mut out = String::new();
    let mut word: Vec<char> = Vec::new();
    let is_word = |c: char| c.is_ascii_alphabetic() || matches!(c, '`' | '\'' | '’');
    for c in lower.into_iter().chain(std::iter::once(' ')) {
        if is_word(c) {
            word.push(c);
        } else {
            if !word.is_empty() {
                out.push_str(&word_to_cyrillic(&word));
                word.clear();
            }
            out.push(c);
        }
    }
    out.pop();
    let mut chars = out.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => out,
    }
}

/// What to search TMDB under for a name written back in Cyrillic, best first: all of it, then its first two words
/// and its first word, which TMDB still finds the film by where one later word came out spelled another way.
pub fn queries(cyrillic: &str) -> Vec<String> {
    let words: Vec<&str> = cyrillic.split_whitespace().collect();
    let mut out = vec![cyrillic.trim().to_string()];
    if words.len() > 2 {
        out.push(words[..2].join(" "));
    }
    if words.len() > 1 && words[0].chars().count() >= 4 {
        out.push(words[0].to_string());
    }
    out.dedup();
    out
}

/// A loose key of a name in either alphabet: what is left when the letters that Russian spelled in Latin letters
/// disagrees on are dropped (й, и, ы, ь, ъ and the `j`, `y`, `i` they are written with) or merged (щ with ш, ё with е,
/// `kh` with `h`). Two names with one key are one name spelled two ways.
pub fn skeleton(name: &str) -> String {
    let mut latin = String::new();
    for c in name.to_lowercase().chars() {
        let s = match c {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' | 'ё' | 'э' | 'є' => "e",
            'ж' => "Z",
            'з' => "z",
            'и' | 'і' | 'ї' | 'й' | 'ы' | 'ь' | 'ъ' => "",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' | 'ў' => "u",
            'ф' => "f",
            'х' => "H",
            'ц' => "C",
            'ч' => "Q",
            'ш' | 'щ' => "W",
            'ю' => "u",
            'я' => "a",
            other => {
                latin.push(other);
                ""
            }
        };
        latin.push_str(s);
    }
    // The Latin spellings of the same sounds; the longest groups first.
    for (from, to) in [
        ("shch", "W"),
        ("sch", "W"),
        ("zh", "Z"),
        ("kh", "H"),
        ("ch", "Q"),
        ("sh", "W"),
        ("ts", "C"),
        ("tz", "C"),
        ("yo", "e"),
        ("jo", "e"),
        ("h", "H"),
        ("x", "ks"),
        ("c", "C"),
        ("w", "v"),
        ("q", "k"),
        // Сч sounds as щ ("Счастливчик", "Shchastlivchik").
        ("sQ", "W"),
    ] {
        latin = latin.replace(from, to);
    }
    let mut out = String::new();
    for c in latin.chars() {
        if matches!(c, 'j' | 'y' | 'i') || !c.is_alphanumeric() {
            continue;
        }
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_latin_name_without_english_words_may_be_russian() {
        for name in
            ["Tainaya zhizn` domashnih zhyvotnyh", "Ivan Vasilyevich menyaet professiyu", "Moskva slezam ne verit", "Zhmurki", "Heat"]
        {
            assert!(may_be_russian(name), "{name}");
        }
        for name in [
            "The Secret Life of Pets",
            "Tokyo Story of a Family",
            "Тайная жизнь",
            "Amélie",
            "Das Boot ü",
            "1917",
            "Ocean's Eleven and Twelve",
        ] {
            assert!(!may_be_russian(name), "{name}");
        }
    }

    #[test]
    fn a_name_is_written_back_as_russian_spells_it() {
        assert_eq!(to_cyrillic("Tainaya zhizn` domashnih zhyvotnyh"), "Тайная жизнь домашних животных");
        assert_eq!(to_cyrillic("Tainaya zhizn' domashnikh zhivotnykh 2"), "Тайная жизнь домашних животных 2");
        assert_eq!(to_cyrillic("Brilliantovaya ruka"), "Бриллиантовая рука");
        assert_eq!(to_cyrillic("Zhmurki"), "Жмурки");
        assert_eq!(to_cyrillic("Moskva slezam ne verit"), "Москва слезам не верит");
        assert_eq!(to_cyrillic("Belyy Bim Chernoe ukho"), "Белый бим черное ухо");
        // A guess, close enough for TMDB to find it by: Russian writes this щ as сч.
        assert_eq!(to_cyrillic("Shchastlivchik"), "Щастливчик");
    }

    #[test]
    fn spellings_of_one_name_share_a_skeleton() {
        let ru = skeleton("Тайная жизнь домашних животных");
        for spelled in ["Tainaya zhizn` domashnih zhyvotnyh", "Tajnaja zhizn' domashnih zhivotnyh", "Taynaya zhizn domashnikh zhivotnykh"] {
            assert_eq!(skeleton(spelled), ru, "{spelled}");
        }
        assert_eq!(skeleton("Ivan Vasilyevich menyaet professiyu"), skeleton("Иван Васильевич меняет профессию"));
        assert_eq!(skeleton("Ironiya sudby, ili S lyogkim parom!"), skeleton("Ирония судьбы, или С лёгким паром!"));
        assert_eq!(skeleton("Moskva slezam ne verit"), skeleton("Москва слезам не верит"));
        assert_eq!(skeleton("Shchastlivchik"), skeleton("Счастливчик"));
        assert_eq!(skeleton("Belyy Bim Chernoe ukho"), skeleton("Белый Бим Чёрное ухо"));
        // The sequel is another film, and so is another name.
        assert_ne!(skeleton("Tainaya zhizn domashnih zhivotnyh"), skeleton("Тайная жизнь домашних животных 2"));
        assert_ne!(skeleton("Tainaya zhizn"), skeleton("Тайная жизнь пчёл"));
    }

    #[test]
    fn searches_widen_from_the_whole_name() {
        assert_eq!(queries("Тайная жизнь домашних животных"), vec!["Тайная жизнь домашних животных", "Тайная жизнь", "Тайная"]);
        assert_eq!(queries("Жмурки"), vec!["Жмурки"]);
        assert_eq!(queries("Ну погоди"), vec!["Ну погоди"]);
    }
}
