//! Whether a reply translated its source, and whether there was anything to translate.

use crate::request::Direction;
use crate::text::{has_han, is_han};

fn han(text: &str) -> usize {
    text.chars().filter(|c| is_han(*c)).count()
}

fn latin(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphabetic() && !is_han(*c)).count()
}

/// Whether a reply didn't really translate its source:
/// - it copied the Chinese, keeping at least half of the source's Chinese characters and adding little
///   English (a translation that quotes a sign or a name in Chinese adds plenty, so it passes);
/// - or it summarised or dropped part of it: English runs two to four letters per Chinese character, so
///   a reply with fewer than 0.6 can't be the whole text.
pub fn is_untranslated(english: &str, source: &str) -> bool {
    let chinese = han(source);
    let added = latin(english) as i64 - latin(source) as i64;
    let copied = han(english) * 2 >= chinese && added * 2 < chinese as i64;
    let cut_short = chinese >= 20 && added * 5 < chinese as i64 * 3;
    chinese >= 4 && (copied || cut_short)
}

/// Whether a Translation is worth showing again. Stricter than `is_untranslated`, which lets a few
/// characters copied back be shown: asking again may do better.
pub fn is_keepable(reply: &str, source: &str, direction: Direction) -> bool {
    if reply.trim().is_empty() {
        return false;
    }
    if direction == Direction::Learn {
        // With all the Chinese still there, only English added to it says it was translated.
        return han(source) == 0 || han(reply) < han(source) || latin(reply) > latin(source);
    }
    // Changing only the punctuation isn't translating it.
    let words = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    words(reply) != words(source) || !needs_translation(source, direction)
}

/// Whether text has anything to translate. For Reverse that is words beyond the URLs, @mentions,
/// #hashtags and numbers that are kept as they are.
pub fn needs_translation(text: &str, direction: Direction) -> bool {
    if direction == Direction::Learn {
        return has_han(text);
    }
    text.replace(is_han, " ").split_whitespace().any(|word| {
        let is_kept = word.starts_with(['@', '#']) || word.contains("://") || word.starts_with("www.");
        !is_kept && word.contains(char::is_alphabetic)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_untranslated_replies() {
        let diary = "第80天，我和小王一起去香山爬山。";
        assert!(is_untranslated(diary, diary) && is_untranslated("第80天,我和小王一起去香山爬山.", diary));
        assert!(!is_untranslated("Day 80: I went hiking at Xiangshan (香山) with Xiao Wang.", diary));
        let sign = "牌子上写着“禁止停车请勿占用消防通道”";
        assert!(!is_untranslated("The sign says “禁止停车请勿占用消防通道” (no parking, keep the fire lane clear).", sign));
        let mixed = "今天的会议改到明天下午了. The agenda stays the same.";
        assert!(is_untranslated(mixed, mixed) && !is_untranslated("你好", "你好"));
        let long = "今天下午我们一起去图书馆看书。".repeat(3);
        assert!(is_untranslated("We read books.", &long));
        assert!(!is_untranslated(&"This afternoon we went to the library to read. ".repeat(3), &long));
    }

    #[test]
    fn copies_and_blanks_are_not_kept() {
        let learn = |reply, source| is_keepable(reply, source, Direction::Learn);
        let reverse = |reply, source| is_keepable(reply, source, Direction::Reverse);
        assert!(!learn("你好", "你好") && !learn(" 你好。", "你好") && !learn(" \n", "你好") && !learn("@amy 你好", "@amy 你好"));
        assert!(learn("Hello", "你好") && learn("10", "十") && learn("The sign says 你好", "你好") && learn("OK.", "OK."));
        assert!(!reverse("你好 friend", "你好 friend") && !reverse("你好 friend。", "你好 friend") && !reverse("", "Hello"));
        assert!(reverse("你好", "Hello") && reverse("123 @bob", "123 @bob"));
    }

    #[test]
    fn knows_what_needs_no_translation() {
        let reverse = |text| needs_translation(text, Direction::Reverse);
        assert!(!reverse("123 @bob #tag https://example.com www.a.com 你好") && reverse("See you @bob") && reverse("hello你好"));
        assert!(
            needs_translation("这个 feature", Direction::Learn) && !needs_translation("https://example.com", Direction::Learn)
        );
    }
}
