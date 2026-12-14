//! The app's languages on the bridge's side.
//!
//! Every text is written in Russian; the other languages are tables the app bundles, one file each
//! (`lang_en.tsv` …), built into the bridge as they are: a line is the Russian text, a tab, and its
//! translation, with `\n`, `\t` and `\\` standing for a line break, a tab and a backslash. A text
//! with values in it has them as `{0}`, `{1}`… on both sides, in whatever order the language puts
//! them.
//!
//! The bridge translates what it draws and writes itself: the chart's captions (on the phone,
//! where the chart is drawn) and the report files (wherever the engine runs, in the language the
//! call names). Its errors, notices and the station's steps it leaves in Russian: they may be made
//! on a station several phones share, and each phone translates them as it shows them
//! ([`tr_in`] is the same matching, kept here for the chart's own notes).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The languages besides Russian, by code, with their tables.
const TABLES: [(&str, &str); 3] = [
    ("en", include_str!("../../android/app/src/androidMain/assets/lang_en.tsv")),
    ("es", include_str!("../../android/app/src/androidMain/assets/lang_es.tsv")),
    ("uk", include_str!("../../android/app/src/androidMain/assets/lang_uk.tsv")),
];

/// The phone's language: 0 for Russian, else one past its place in [`TABLES`].
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// Speak `code` from now on ("ru", "en", "es", "uk"); another code is Russian.
pub fn set(code: &str) {
    CURRENT.store(place(code).map_or(0, |at| at + 1), Ordering::Relaxed);
}

/// The phone's language code.
pub fn current() -> &'static str {
    match CURRENT.load(Ordering::Relaxed) {
        0 => "ru",
        at => TABLES[at - 1].0,
    }
}

fn place(code: &str) -> Option<usize> {
    TABLES.iter().position(|(known, _)| *known == code)
}

/// One language's table: the texts by their Russian, and those with values as patterns.
struct Table {
    exact: HashMap<String, String>,
    patterns: Vec<(Pattern, String)>,
}

fn table(at: usize) -> &'static Table {
    static LOADED: [OnceLock<Table>; 3] = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    LOADED[at].get_or_init(|| Table::of(parse(TABLES[at].1)))
}

impl Table {
    fn of(exact: HashMap<String, String>) -> Table {
        let mut patterns: Vec<(Pattern, String)> = exact
            .iter()
            .filter(|(key, _)| key.contains('{'))
            .filter_map(|(key, value)| Pattern::of(key).map(|pattern| (pattern, value.clone())))
            .collect();
        // The one that says most first: "{0} МБ" would take any text that ends so.
        patterns.sort_by(|a, b| b.0.said().cmp(&a.0.said()).then_with(|| a.1.cmp(&b.1)));
        Table { exact, patterns }
    }
}

/// The lines of a table file: Russian, a tab, the translation. Blank lines and lines starting
/// with `#` say nothing; a line with no translation is left out.
fn parse(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let (key, value) = line.split_once('\t')?;
            let value = unescape(value);
            (!value.is_empty()).then(|| (unescape(key), value))
        })
        .collect()
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// `key` in the phone's language, Russian where the table has none.
pub fn tr(key: &str) -> String {
    tr_for(current(), key)
}

/// `key` in the language `code`.
pub fn tr_for(code: &str, key: &str) -> String {
    match place(code) {
        Some(at) => table(at).exact.get(key).cloned().unwrap_or_else(|| key.to_string()),
        None => key.to_string(),
    }
}

/// `key` in the language `code` with its `{0}`, `{1}`… replaced by `args`.
pub fn tr_args(code: &str, key: &str, args: &[&dyn std::fmt::Display]) -> String {
    fill(&tr_for(code, key), &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
}

/// A Russian text made elsewhere in the phone's language: as a whole, by the pattern of a text
/// with values (the values themselves looked up as whole texts), or line by line.
pub fn tr_in(text: &str) -> String {
    match CURRENT.load(Ordering::Relaxed) {
        0 => text.to_string(),
        at => translate_in(table(at - 1), text),
    }
}

fn translate_in(table: &Table, text: &str) -> String {
    if let Some(found) = table.exact.get(text) {
        return found.clone();
    }
    for (pattern, value) in &table.patterns {
        if let Some(values) = pattern.matches(text) {
            let values: Vec<String> =
                values.iter().map(|value| table.exact.get(value).cloned().unwrap_or_else(|| value.clone())).collect();
            return fill(value, &values);
        }
    }
    if text.contains('\n') {
        return text.split('\n').map(|line| translate_in(table, line)).collect::<Vec<_>>().join("\n");
    }
    text.to_string()
}

/// `template` with each `{n}` replaced by `values[n]`; a `{n}` with no value stays.
fn fill(template: &str, values: &[String]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}');
        let index = close.and_then(|close| after[..close].parse::<usize>().ok());
        match (close, index.and_then(|index| values.get(index))) {
            (Some(close), Some(value)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A text with values, as the literal pieces between its `{n}` and the order the values come in.
struct Pattern {
    pieces: Vec<String>,
    slots: Vec<usize>,
}

impl Pattern {
    /// How much of a text the pattern fixes: the length of its literal pieces.
    fn said(&self) -> usize {
        self.pieces.iter().map(|piece| piece.chars().count()).sum()
    }

    /// `None` for a text whose values stand side by side: nothing would tell them apart.
    fn of(key: &str) -> Option<Self> {
        let mut pieces = vec![String::new()];
        let mut slots = Vec::new();
        let mut rest = key;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let close = after.find('}')?;
            let index: usize = after[..close].parse().ok()?;
            pieces.last_mut()?.push_str(&rest[..open]);
            slots.push(index);
            pieces.push(String::new());
            rest = &after[close + 1..];
        }
        pieces.last_mut()?.push_str(rest);
        if slots.is_empty() {
            return None;
        }
        let apart = pieces[1..pieces.len() - 1].iter().all(|piece| !piece.is_empty());
        apart.then_some(Self { pieces, slots })
    }

    /// The values of `text` by their index, when it reads as this pattern. Each value is as short
    /// as it can be, but the last, which runs to what ends the text.
    fn matches(&self, text: &str) -> Option<Vec<String>> {
        let first = &self.pieces[0];
        let last = self.pieces.last()?;
        if !text.starts_with(first.as_str()) || text.len() < first.len() + last.len() {
            return None;
        }
        let mut rest = &text[first.len()..];
        let mut found: Vec<&str> = Vec::with_capacity(self.slots.len());
        for (at, piece) in self.pieces[1..].iter().enumerate() {
            let is_last = at == self.pieces.len() - 2;
            let end = if is_last {
                if !rest.ends_with(piece.as_str()) {
                    return None;
                }
                rest.len() - piece.len()
            } else {
                rest.find(piece.as_str())?
            };
            found.push(&rest[..end]);
            rest = &rest[end + piece.len()..];
        }
        let most = self.slots.iter().max().copied()?;
        let mut values = vec![String::new(); most + 1];
        for (slot, value) in self.slots.iter().zip(found) {
            values[*slot] = value.to_string();
        }
        Some(values)
    }
}

#[cfg(test)]
mod tests {
    use super::{fill, parse, translate_in, Pattern, Table, TABLES};
    use std::collections::HashMap;

    fn table(lines: &str) -> Table {
        Table::of(parse(lines))
    }

    #[test]
    fn a_text_made_elsewhere_is_found_whole_by_its_pattern_or_line_by_line() {
        let table = table(
            "Нет связи\tNo connection\n\
             Ядро {0} потеряло связь\tCore {0} lost its connection\n\
             Осталось {0} из {1}\t{1} total, {0} left\n\
             ручной\tmanual\n\
             Вход: {0}\tEntry: {0}\n\
             # a note\n\
             Пусто\t\n",
        );
        assert_eq!(translate_in(&table, "Нет связи"), "No connection");
        assert_eq!(translate_in(&table, "Ядро Bin-FUT потеряло связь"), "Core Bin-FUT lost its connection");
        assert_eq!(translate_in(&table, "Осталось 5 из 30"), "30 total, 5 left", "the values in the language's order");
        assert_eq!(translate_in(&table, "Вход: ручной"), "Entry: manual", "a value that is a text of its own");
        assert_eq!(translate_in(&table, "Нет связи\nЯдро A потеряло связь"), "No connection\nCore A lost its connection");
        assert_eq!(translate_in(&table, "Что-то новое"), "Что-то новое", "unknown stays Russian");
        assert_eq!(translate_in(&table, "Пусто"), "Пусто", "a line with no translation is none");
        assert!(!table.exact.contains_key("# a note"));
    }

    #[test]
    fn the_bridges_own_words_read_in_every_language() {
        let en = super::table(0);
        assert_eq!(translate_in(en, "Ядро Bin-FUT потеряло связь"), "Core Bin-FUT lost connection");
        assert_eq!(
            translate_in(en, "Сервер недоступен. Проверьте адрес, порт SSH и сеть. Подробности: timed out"),
            "The server is unreachable. Check the address, the SSH port and the network. Details: timed out"
        );
        // "{0} МБ" would take it too: the pattern that fixes more of the text wins.
        assert_eq!(
            translate_in(en, "Свободно 120 МБ оперативной памяти. Ядра: A, B"),
            "120 MB of RAM free. Cores: A, B"
        );
        let uk = super::table(2);
        assert_eq!(translate_in(uk, "Станция не отвечает."), "Станція не відповідає.");
        assert_eq!(super::tr_for("es", "Цена входа"), "Precio de entrada");
        assert_eq!(super::tr_for("ru", "Цена входа"), "Цена входа");
    }

    #[test]
    fn values_fill_their_places_and_escapes_read_back() {
        let values = vec!["a".to_string(), "b".to_string()];
        assert_eq!(fill("{1} then {0}, {2} stays {x}", &values), "b then a, {2} stays {x}");
        let read = parse("Строка\\nвторая\tLine\\nsecond\\tand \\\\ slash\n");
        assert_eq!(read.get("Строка\nвторая").map(String::as_str), Some("Line\nsecond\tand \\ slash"));
        assert!(Pattern::of("{0}{1}").is_none(), "values side by side cannot be told apart");
        assert!(Pattern::of("Без значений").is_none());
    }

    #[test]
    fn the_bundled_tables_are_whole() {
        // Every language has the same texts, each with the same values as its Russian.
        let tables: Vec<(&str, HashMap<String, String>)> = TABLES.iter().map(|(code, text)| (*code, parse(text))).collect();
        let slots = |text: &str| {
            let mut found: Vec<String> = Vec::new();
            let mut rest = text;
            while let Some(open) = rest.find('{') {
                let after = &rest[open + 1..];
                let Some(close) = after.find('}') else { break };
                if after[..close].parse::<usize>().is_ok() {
                    found.push(after[..close].to_string());
                }
                rest = &after[close + 1..];
            }
            found.sort();
            found
        };
        for (code, table) in &tables {
            for (key, value) in table {
                assert_eq!(slots(key), slots(value), "{code}: «{key}» → «{value}»");
            }
            for (other, other_table) in &tables {
                let missing: Vec<&String> = other_table.keys().filter(|key| !table.contains_key(*key)).take(5).collect();
                assert!(missing.is_empty(), "{code} lacks what {other} has: {missing:?}");
            }
        }
    }
}
