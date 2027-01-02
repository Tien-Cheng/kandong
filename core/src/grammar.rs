//! Grammar patterns in a text, such as 虽然…但是, found by rule from its words alone: see
//! the packs in `grammar/` for the patterns, and its README for how they are written.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use crate::analysis::{OfflineAnalysis, Segment};

/// The widest `…` and `……`, in segments.
const IN_CLAUSE: usize = 14;
const IN_SENTENCE: usize = 40;

/// A file of patterns: those of some HSK levels.
#[derive(Debug)]
pub struct Pack {
    /// "HSK 1–2".
    pub name: String,
    /// Higher in a newer one.
    pub version: u32,
    pub patterns: Vec<Pattern>,
}

#[derive(Debug)]
pub struct Pattern {
    /// As it is known: "虽然…但是".
    pub name: String,
    pub meaning: String,
    why: String,
    pub example: String,
    pub example_meaning: String,
    forms: Vec<Vec<Token>>,
}

/// The patterns to look for.
#[derive(Debug, Default)]
pub struct Grammar(Vec<Known>);

#[derive(Debug)]
struct Known {
    pattern: Arc<Pattern>,
    level: Arc<str>,
    is_shown: bool,
}

#[derive(Debug)]
struct Token {
    what: What,
    is_optional: bool,
    is_marked: bool,
}

#[derive(Debug)]
enum What {
    /// Any of these words, however they were divided, each with its pinyin if that matters.
    Words(Vec<(String, Option<String>)>),
    Verb,
    Any,
    /// The last marked `Verb` or `Any` again.
    Same,
    Gap {
        crosses_clauses: bool,
    },
    Start,
    End,
    Not(Box<Token>),
    /// None of these words come just before.
    NotAfter(Vec<String>),
}

/// A pattern in a text, with what it does there.
#[derive(Clone, Debug)]
pub struct Found {
    pub pattern: Arc<Pattern>,
    /// The name of its pack.
    pub level: Arc<str>,
    /// Why it is used here, with the text's own words.
    pub why: String,
    /// The clauses it was first found in, as segments.
    pub place: Range<usize>,
    /// The words that make it, wherever it was found, as segments.
    pub words: BTreeSet<usize>,
}

impl Pack {
    /// Says what is wrong with a file that isn't a whole pack, such as a download cut short.
    pub fn parse(text: &str) -> Result<Self, String> {
        let header = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)).map(str::trim);
        let name = header("# name:").ok_or("it has no name")?.to_owned();
        let version = header("# version:").and_then(|version| version.parse().ok()).ok_or("it has no version")?;
        if header("# end").is_none() {
            return Err("its end is missing".into());
        }
        let blocks = text.split("\n\n").map(|block| block.lines().filter(|line| !line.starts_with('#')).collect::<Vec<_>>());
        let blocks = blocks.filter(|lines| lines.iter().any(|line| !line.trim().is_empty()));
        let patterns = blocks.map(|lines| Pattern::parse(&lines).ok_or_else(|| format!("“{}” isn’t written right", lines[0])));
        Ok(Self { name, version, patterns: patterns.collect::<Result<_, _>>()? })
    }
}

impl Pattern {
    fn parse(lines: &[&str]) -> Option<Self> {
        let pair = |line: &str| line.split_once(" | ").map(|(a, b)| (a.to_owned(), b.to_owned()));
        let (first, rest) = lines.split_first()?;
        let (forms, rest): (Vec<&str>, Vec<&str>) = rest.iter().partition(|line| line.starts_with("= "));
        let [why, example] = rest[..] else { return None };
        let ((name, meaning), (example, example_meaning)) = (pair(first)?, pair(example)?);
        let forms: Vec<Vec<Token>> = forms.iter().map(|form| form[2..].split_whitespace().map(Token::parse).collect()).collect();
        (!forms.is_empty()).then(|| Self { name, meaning, why: why.to_owned(), example, example_meaning, forms })
    }
}

impl Token {
    fn parse(text: &str) -> Self {
        if let Some(text) = text.strip_prefix("<!") {
            return Self {
                what: What::NotAfter(text.split('|').map(str::to_owned).collect()),
                is_optional: false,
                is_marked: false,
            };
        }
        if let Some(text) = text.strip_prefix('!') {
            return Self { what: What::Not(Box::new(Self::parse(text))), is_optional: false, is_marked: false };
        }
        let (text, is_optional) = text.strip_suffix('?').map_or((text, false), |text| (text, true));
        let (text, is_bracketed) =
            text.strip_prefix('[').and_then(|text| text.strip_suffix(']')).map_or((text, false), |text| (text, true));
        let word = |text: &str| match text.split_once(':') {
            Some((word, pinyin)) => (word.to_owned(), Some(pinyin.to_owned())),
            None => (text.to_owned(), None),
        };
        let what = match text {
            "V" => What::Verb,
            "W" => What::Any,
            "=" => What::Same,
            "…" => What::Gap { crosses_clauses: false },
            "……" => What::Gap { crosses_clauses: true },
            "^" => What::Start,
            "$" => What::End,
            _ => What::Words(text.split('|').map(word).collect()),
        };
        let is_marked = is_bracketed || matches!(what, What::Words(_));
        Self { what, is_optional, is_marked }
    }

    /// Whether it takes up words, and so has a number in the why.
    fn is_part(&self) -> bool {
        !matches!(self.what, What::Start | What::End | What::Not(_) | What::NotAfter(_))
    }

    /// Where it may end if it starts at `at`, likeliest first. `same` is the last marked `Verb` or `Any`.
    fn ends(&self, text: &[Segment], at: usize, same: Option<&str>) -> Vec<usize> {
        let word = text.get(at).filter(|segment| segment.is_word());
        let one = |is_it: bool| if is_it { vec![at + 1] } else { vec![] };
        let mut ends = match &self.what {
            What::Words(words) => {
                // The longest first: 但是 before 但.
                let mut ends: Vec<_> =
                    words.iter().filter_map(|(word, pinyin)| spell(text, at, word, pinyin.as_deref())).collect();
                ends.sort_unstable_by(|a, b| b.cmp(a));
                ends
            }
            What::Verb => one(word.is_some_and(is_verb)),
            What::Any => one(word.is_some()),
            What::Same => one(word.is_some_and(|word| Some(word.text.as_str()) == same)),
            What::Gap { crosses_clauses } => {
                let most = if *crosses_clauses { IN_SENTENCE } else { IN_CLAUSE };
                let goes_on = |segment: &&Segment| match pause(segment) {
                    Pause::None => true,
                    Pause::Clause => *crosses_clauses,
                    Pause::Sentence => false,
                };
                (1..=text[at..].iter().take(most).take_while(goes_on).count()).map(|length| at + length).collect()
            }
            What::Start => return if at == 0 || pause(&text[at - 1]) != Pause::None { vec![at] } else { vec![] },
            What::End => {
                return if text.get(at).is_none_or(|segment| pause(segment) != Pause::None) { vec![at] } else { vec![] };
            }
            What::NotAfter(words) => {
                let before = at.checked_sub(1).map_or("", |before| text[before].text.as_str());
                return if words.iter().any(|word| before.ends_with(word.as_str())) { vec![] } else { vec![at] };
            }
            What::Not(other) => return if other.ends(text, at, same).is_empty() { vec![at] } else { vec![] },
        };
        if self.is_optional {
            // What is there is taken in, but a gap is as short as it can be.
            let first = if matches!(self.what, What::Gap { .. }) { 0 } else { ends.len() };
            ends.insert(first, at);
        }
        ends
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pause {
    None,
    Clause,
    Sentence,
}

fn pause(segment: &Segment) -> Pause {
    if segment.is_word() {
        Pause::None
    } else if segment.text.contains(['。', '！', '？', '!', '?', '；', '\n']) {
        Pause::Sentence
    } else if segment.text.contains('，')
        || segment.text.trim_start_matches([' ', '”', '’', '」', '）', ')', '"']).starts_with(|c: char| {
            // An emoji, say, ends a clause as well as a comma does.
            !c.is_alphanumeric() && !"、“‘「《〈（(\"'@#%-·".contains(c)
        })
    {
        Pause::Clause
    } else {
        Pause::None
    }
}

/// Where `word` ends if it is at `at`, in one segment or several.
fn spell(text: &[Segment], at: usize, word: &str, pinyin: Option<&str>) -> Option<usize> {
    let mut rest = word;
    for (length, segment) in text[at..].iter().enumerate() {
        rest = rest.strip_prefix(segment.text.as_str()).filter(|_| segment.is_word())?;
        if rest.is_empty() {
            return pinyin.is_none_or(|pinyin| segment.pinyin().eq_ignore_ascii_case(pinyin)).then_some(at + length + 1);
        }
    }
    None
}

/// The dictionary doesn't name parts of speech, but gives a verb as "to …".
fn is_verb(word: &Segment) -> bool {
    const OTHERS: &str = "了着过的得地不没就都也还又再才很太最更把被比对从向和跟与为给到在有个一";
    !(word.text.chars().count() == 1 && OTHERS.contains(&word.text)) && word.definitions.iter().any(|sense| is_to(sense))
}

/// "to eat" or "(coll.) to eat", but not "next to".
fn is_to(sense: &str) -> bool {
    let sense = sense.trim_start();
    let sense = if sense.starts_with('(') { sense.split_once(')').map_or("", |(_, rest)| rest).trim_start() } else { sense };
    sense.starts_with("to ")
}

/// A form's tokens and where each was found.
type Places = Vec<Range<usize>>;

fn matches(tokens: &[Token], text: &[Segment], at: usize, same: Option<&str>) -> Option<Places> {
    let Some((token, rest)) = tokens.split_first() else { return Some(vec![]) };
    token.ends(text, at, same).into_iter().find_map(|end| {
        let is_class = matches!(token.what, What::Verb | What::Any) && token.is_marked && end > at;
        let same = if is_class { Some(text[at].text.as_str()) } else { same };
        let mut places = matches(rest, text, end, same)?;
        places.insert(0, at..end);
        Some(places)
    })
}

/// Divides the words the dictionary has that hold a piece of grammar, such as 等一下 and 才能. Gives
/// with each segment the place of the one it is from.
fn divided(text: &[Segment]) -> Vec<(usize, Segment)> {
    let mut all = vec![];
    for (at, segment) in text.iter().enumerate() {
        let chars: Vec<char> = segment.text.chars().collect();
        let lengths: &[usize] = match chars[..] {
            _ if !segment.is_word() => &[],
            [_, '一', '下'] => &[1, 2],
            [a, '一', b] if a == b => &[1, 1, 1],
            ['一', c] if "个天句次口条张件本种杯块家年分步遍".contains(c) => &[1, 1],
            ['才', '能'] | ['把', '门'] | ['事', '由'] | ['趁', _] => &[1, 1],
            ['往' | '向' | '朝', c] if "前后上下左右东西南北里外".contains(c) => &[1, 1],
            [c, '给'] if "发送交还借寄递卖留带".contains(c) => &[1, 1],
            _ => &[],
        };
        if lengths.is_empty() {
            all.push((at, segment.clone()));
        }
        let mut start = 0;
        for length in lengths {
            let part = start..start + length;
            let syllables = if segment.is_aligned() { segment.syllables[part.clone()].to_vec() } else { vec![] };
            all.push((at, Segment { text: chars[part].iter().collect(), syllables, ..segment.clone() }));
            start += length;
        }
    }
    all
}

struct Match {
    pattern: usize,
    form: usize,
    places: Places,
    words: BTreeSet<usize>,
}

fn find_in(known: &[Known], text: &[Segment]) -> Vec<Match> {
    let mut found: Vec<Match> = vec![];
    let forms = known
        .iter()
        .enumerate()
        .flat_map(|(at, known)| known.pattern.forms.iter().enumerate().map(move |(nth, form)| (at, nth, form)));
    for (pattern, nth, form) in forms {
        let mut at = 0;
        while at < text.len() {
            let Some(places) = matches(form, text, at, None) else {
                at += 1;
                continue;
            };
            let marked = form.iter().zip(&places).filter(|(token, _)| token.is_marked);
            let words: BTreeSet<usize> = marked.flat_map(|(_, place)| place.clone()).collect();
            at = words.last().map_or(at, |last| *last).max(at) + 1;
            found.push(Match { pattern, form: nth, places, words });
        }
    }
    // 了 in 太贵了 is 太…了, and nothing else.
    let is_within = |a: &Match, b: &Match| {
        a.words.is_subset(&b.words) && (a.words.len() < b.words.len() || (b.pattern, b.form) < (a.pattern, a.form))
    };
    let is_own: Vec<bool> = found.iter().map(|a| !found.iter().any(|b| is_within(a, b))).collect();
    let mut is_own = is_own.into_iter();
    found.retain(|_| is_own.next().unwrap_or(true));
    found
}

impl Grammar {
    /// The patterns of all of `packs`, in order of level. Those not to be shown are still looked for, as
    /// their words would otherwise be taken for part of another pattern.
    pub fn new(packs: impl IntoIterator<Item = (Pack, bool)>) -> Self {
        let known = packs.into_iter().flat_map(|(pack, is_shown)| {
            let level: Arc<str> = pack.name.into();
            pack.patterns.into_iter().map(move |pattern| Known {
                pattern: Arc::new(pattern),
                level: Arc::clone(&level),
                is_shown,
            })
        });
        Self(known.collect())
    }

    /// The patterns in a text, each once, in the order they come up.
    pub fn find(&self, analysis: &OfflineAnalysis) -> Vec<Found> {
        let whole = std::iter::once(0..analysis.segments.len()).filter(|_| analysis.passages.is_empty());
        let mut all: Vec<Found> = vec![];
        for range in whole.chain(analysis.passages.iter().map(|passage| passage.range())) {
            let (from, text): (Vec<usize>, Vec<Segment>) = divided(&analysis.segments[range.clone()]).into_iter().unzip();
            let text = text.as_slice();
            // Where the segment at `at` is in the whole text; past the end, where this part of it ends.
            let whole = |at: usize| from.get(at).map_or(range.end, |at| at + range.start);
            let mut matches = find_in(&self.0, text);
            matches.sort_by_key(|found| (found.words.first().copied(), found.pattern));
            for Match { pattern, form, places, words } in matches {
                let Known { pattern, level, is_shown } = &self.0[pattern];
                if !is_shown {
                    continue;
                }
                let words = words.into_iter().map(whole);
                if let Some(found) = all.iter_mut().find(|found| Arc::ptr_eq(&found.pattern, pattern)) {
                    found.words.extend(words);
                    continue;
                }
                let (start, end) = (places.first().map_or(0, |p| p.start), places.last().map_or(0, |p| p.end));
                let ends = |segment: &Segment| pause(segment) != Pause::None;
                let start = text[..start].iter().rposition(ends).map_or(0, |at| at + 1);
                let end = text[end..].iter().position(ends).map_or(text.len(), |at| end + at);
                let parts = pattern.forms[form].iter().zip(&places).filter(|(token, _)| token.is_part()).map(|(_, place)| place);
                let why = why(pattern, text, parts);
                all.push(Found {
                    pattern: Arc::clone(pattern),
                    level: Arc::clone(level),
                    why,
                    place: whole(start)..whole(end),
                    words: words.collect(),
                });
            }
        }
        all
    }
}

/// Puts what the numbered tokens matched in place of {1}, {2}…
fn why<'a>(pattern: &Pattern, text: &[Segment], parts: impl Iterator<Item = &'a Range<usize>>) -> String {
    parts.enumerate().fold(pattern.why.to_owned(), |why, (at, place)| {
        let said: String = text[place.clone()].iter().map(|segment| segment.text.as_str()).collect();
        let said = said.trim_matches(|c: char| !c.is_alphanumeric());
        why.replace(&format!("{{{}}}", at + 1), said)
    })
}
