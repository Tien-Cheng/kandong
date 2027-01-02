//! How a character that can be read several ways (多音字) reads where it stands alone as a word.
//!
//! Inside longer words the dictionary already knows: 银行 yín háng, 睡着 shuì zháo.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::pinyin::Syllable;

/// A word with its part of speech, in jieba's tags: n noun, v verb, a adjective, d adverb,
/// r pronoun, m number, q measure word, p preposition.
#[derive(Clone, Copy, Debug)]
pub struct Word<'a> {
    pub text: &'a str,
    pub tag: &'a str,
}

/// The usual reading of the commonest characters on their own.
fn usual(c: char) -> Option<&'static str> {
    Some(match c {
        '还' => "hái",
        '得' => "děi",
        '了' => "le",
        '着' => "zhe",
        '行' => "xíng",
        '长' => "cháng",
        '重' => "zhòng",
        '数' => "shù",
        '背' => "bèi",
        '假' => "jiǎ",
        '难' => "nán",
        '种' => "zhǒng",
        '只' => "zhǐ",
        '都' => "dōu",
        '会' => "huì",
        '好' => "hǎo",
        '和' => "hé",
        '为' => "wèi",
        '差' => "chà",
        '地' => "dì",
        '便' => "biàn",
        '觉' => "jué",
        '乐' => "lè",
        '教' => "jiāo",
        '调' => "tiáo",
        '空' => "kōng",
        '几' => "jǐ",
        '少' => "shǎo",
        '应' => "yīng",
        '当' => "dāng",
        '间' => "jiān",
        '分' => "fēn",
        '量' => "liàng",
        '处' => "chù",
        '传' => "chuán",
        '弹' => "dàn",
        '藏' => "cáng",
        '降' => "jiàng",
        '曲' => "qǔ",
        '朝' => "cháo",
        '参' => "cān",
        '称' => "chēng",
        '转' => "zhuǎn",
        '上' => "shàng",
        '相' => "xiāng",
        '强' => "qiáng",
        '省' => "shěng",
        '兴' => "xīng",
        '结' => "jié",
        '倒' => "dào",
        '干' => "gàn",
        '没' => "méi",
        '落' => "luò",
        '率' => "lǜ",
        '模' => "mó",
        '脏' => "zāng",
        '涨' => "zhǎng",
        '炸' => "zhà",
        '累' => "lèi",
        '吐' => "tù",
        '看' => "kàn",
        '哄' => "hǒng",
        '中' => "zhōng",
        '发' => "fā",
        '更' => "gèng",
        '将' => "jiāng",
        '与' => "yǔ",
        '要' => "yào",
        '系' => "xì",
        '正' => "zhèng",
        '散' => "sàn",
        '切' => "qiē",
        '冲' => "chōng",
        '圈' => "quān",
        '挑' => "tiāo",
        '铺' => "pū",
        '折' => "zhé",
        '钻' => "zuān",
        '尽' => "jìn",
        '卷' => "juǎn",
        '卡' => "kǎ",
        '闷' => "mèn",
        '磨' => "mó",
        '塞' => "sāi",
        '载' => "zài",
        '占' => "zhàn",
        '扎' => "zhā",
        '过' => "guò",
        '的' => "de",
        '吗' => "ma",
        '呢' => "ne",
        '吧' => "ba",
        '啊' => "a",
        '大' => "dà",
        '那' => "nà",
        '哪' => "nǎ",
        '谁' => "shéi",
        '把' => "bǎ",
        '给' => "gěi",
        '被' => "bèi",
        '打' => "dǎ",
        '车' => "chē",
        '说' => "shuō",
        '读' => "dú",
        '从' => "cóng",
        '场' => "chǎng",
        '片' => "piàn",
        '喝' => "hē",
        '尾' => "wěi",
        '创' => "chuàng",
        '任' => "rèn",
        '单' => "dān",
        '石' => "shí",
        '曾' => "céng",
        '令' => "lìng",
        '薄' => "báo",
        '露' => "lù",
        '血' => "xuè",
        '熟' => "shú",
        '晕' => "yūn",
        '挣' => "zhèng",
        '盛' => "shèng",
        '吓' => "xià",
        '鲜' => "xiān",
        '削' => "xiāo",
        '攒' => "zǎn",
        '奔' => "bēn",
        '盖' => "gài",
        '查' => "chá",
        '区' => "qū",
        '缝' => "féng",
        '扇' => "shàn",
        '宿' => "sù",
        '咽' => "yàn",
        '勾' => "gōu",
        '划' => "huà",
        '担' => "dān",
        '恶' => "è",
        _ => return None,
    })
}

/// The usual reading of less common characters, counted from a dataset.
fn counted(c: char) -> Option<&'static str> {
    static READINGS: LazyLock<HashMap<char, String>> = LazyLock::new(|| {
        include_str!("../data/usual-readings.tsv")
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter_map(|(c, reading)| Some((c.chars().next()?, Syllable::numbered(reading).text)))
            .collect()
    });
    READINGS.get(&c).map(String::as_str)
}

/// A run of text and the words it is made of, in order and with nothing left out.
pub struct Sentence<'a> {
    text: &'a str,
    words: &'a [Word<'a>],
    last_verb: Option<usize>,
}

impl<'a> Sentence<'a> {
    pub fn new(text: &'a str, words: &'a [Word<'a>]) -> Self {
        Self { text, words, last_verb: words.iter().rposition(|w| w.tag.starts_with('v') && w.text != "是") }
    }

    /// How each word reads, where what is around it says.
    pub fn readings(&self) -> Vec<Option<&'static str>> {
        let mut start = 0;
        (0..self.words.len())
            .map(|at| {
                let (before, rest) = self.text.split_at(start);
                start += self.words[at].text.len();
                let after = &rest[self.words[at].text.len()..];
                let place = Place { words: self.words, at, before, after, last_verb: self.last_verb };
                reading(&place).or_else(|| word_reading(self.words, at))
            })
            .collect()
    }
}

/// Where in a sentence we are.
struct Place<'a> {
    words: &'a [Word<'a>],
    at: usize,
    before: &'a str,
    after: &'a str,
    last_verb: Option<usize>,
}

impl Place<'_> {
    fn previous(&self) -> &str {
        self.at.checked_sub(1).map_or("", |i| self.words[i].text)
    }

    fn previous_is(&self, tags: &[&str]) -> bool {
        self.at > 0 && has_tag(self.words[self.at - 1], tags)
    }

    fn next_is(&self, tags: &[&str]) -> bool {
        self.words.get(self.at + 1).is_some_and(|w| has_tag(*w, tags))
    }

    /// The text just before ends with one of these, separated by spaces.
    fn follows(&self, any: &str) -> bool {
        any.split(' ').any(|s| self.before.ends_with(s))
    }

    /// The text just after starts with one of these, separated by spaces.
    fn precedes(&self, any: &str) -> bool {
        any.split(' ').any(|s| self.after.starts_with(s))
    }

    /// One of these is among the last `count` characters.
    fn recently(&self, count: usize, any: &str) -> bool {
        self.before.chars().rev().take(count).any(|c| any.contains(c))
    }

    /// One of these is among the next `count` characters.
    fn soon(&self, count: usize, any: &str) -> bool {
        self.after.chars().take(count).any(|c| any.contains(c))
    }

    fn ends(&self) -> bool {
        self.after.is_empty()
    }

    /// After a number, or 这, 那, 几… as a measure word is.
    fn counts(&self) -> bool {
        self.previous_is(&["m"]) || self.follows("这 那 哪 每 几 两 半 一 第 多少 好几 这一 那一 某 整")
    }

    /// Any later word is a verb.
    fn verb_follows(&self) -> bool {
        self.last_verb.is_some_and(|verb| verb > self.at)
    }

    /// 慢慢, 一个一个: said twice.
    fn previous_repeats(&self) -> bool {
        let previous: Vec<char> = self.previous().chars().collect();
        let half = previous.len() / 2;
        previous.len() > 1
            && (previous[..half] == previous[half..] || previous[previous.len() - 1] == previous[previous.len() - 2])
    }
}

fn has_tag(word: Word, tags: &[&str]) -> bool {
    tags.iter().any(|tag| word.tag.starts_with(tag))
}

const DEGREE: &str =
    "很 太 这么 那么 多 多么 真 最 更 不 挺 好 非常 特别 比较 有点 有点儿 够 越 越来越 还 不够 变 过 极 十分 稍 略 较";

/// How a word reads, if it is one character whose reading depends on what is around it.
fn reading(p: &Place) -> Option<&'static str> {
    let mut chars = p.words[p.at].text.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    special(c, p).or_else(|| usual(c)).or_else(|| counted(c))
}

/// Where a character isn't read its usual way.
fn special(c: char, p: &Place) -> Option<&'static str> {
    let reading = match c {
        // To give back, rather than "still": 还你, 还钱, 没还。
        '还' if p.precedes("没 不 有 是 在 要 会 能 想 得 可以 挺 真 算 行 好 那么 这么") => return None,
        '还' if p.precedes("你 我 他 她 它 您 给 钱 书 清 款 债 贷 完 掉 回 了 一下 得起 不起 信用卡 花呗") => "huán",
        '还' if p.ends() => "huán",
        '还' if p.follows("要 来 去 想 得 该 能 会 一定 借 必须 应该 记得 忘了 忘记 不用 快 先 没 不") && p.next_is(&["n", "r", "m"]) => "huán",

        // After a verb or adjective it links to how (de); before one it's "must" (děi).
        '得' if p.follows("不 难 值 所 求 取") => "dé",
        '得' if p.precedes("了 过 到 奖 病 分 冠 满分 癌 第 知 以") => {
            // 吃得了 "can eat it", but 考试得了满分 "got".
            if p.precedes("了 过 到") && p.previous_is(&["v"]) && p.previous().chars().count() == 1 { "de" } else { "dé" }
        }
        '得' if p.previous_is(&["v", "a", "z", "i", "l"]) && !p.follows("可能 应该 必须 需要 也许 觉得 知道 是 有 能 会 要") => "de",
        '得' if p.follows("长 跑 走 说 写 做 玩 吃 睡 看 听 学 打 穿 住 过 来 起 变 搞 弄 笑 哭 气 吓 忙 累 高 快 热 冷") => "de",
        '得' if p.ends() => "dé",

        // "Can / can't manage": 吃不了, 受得了.
        '了' if p.at > 1 && p.follows("不 得") && has_tag(p.words[p.at - 2], &["v"]) => {
            // 吃得了, but 考试得了满分 "got".
            if p.follows("得") && p.words[p.at - 2].text.chars().count() > 1 { "le" } else { "liǎo" }
        }

        // Having done it, rather than going across or past: 吃过, but 走过一条街.
        '过' if p.previous_is(&["v"]) && !p.follows("走 跑 穿 越 飞 逃 跳 绕 翻 渡 路 度 超 胜 开") && !p.precedes("年 节 生日 日子 夜 来 去") => "guo",

        // Reaching the end of it: 睡着, 找不着.
        '着' if p.follows("睡 猜 找 逮 够 碰 见 买 点 不 得") && !p.precedes("火") => "zháo",

        // A row, line or trade: 第三行, 这行.
        '行' if p.precedes("人") => "xíng",
        '行' if p.follows("换 跳 空 首 末 前 后 本 同 隔 逐 分") => "háng",
        '行' if p.follows("这 那 哪") && !p.ends() && !p.precedes("吗 不 吧 啊 嘛 了 的") => "háng",
        '行' if p.counts() && !p.follows("这 那 哪") => "háng",

        // To grow, or the head of something.
        '长' if p.precedes("得要命 得不得了 得离谱 得吓人 得多") => "cháng",
        '长' if p.precedes("得 大 高 出 满 胖 成 个 痘 着 草 在 痣 胡子 牙 肉 身体 到 期 于 势") && !p.precedes("长期 期") && !p.follows(DEGREE) => "zhǎng",
        '长' if p.follows("慢慢 越 会 能 自然 又") && p.precedes("了 越") && !p.ends() => "zhǎng",
        '长' if p.precedes("了") && p.after.chars().nth(2).is_some() && !p.follows(DEGREE) => "zhǎng",
        '长' if p.follows("院 部 局 组 班 团 队 会 省 市 县 区 镇 村 州 舰 船 署 厅 科 处 司 社") => "zhǎng",

        // Again: 重说一遍.
        '重' if !p.follows("很 太 更 最 较 体") && p.next_is(&["v"]) => "chóng",
        '重' if p.precedes("来 说 写 做 新 发 试 拍 装 启 读 建 打 走 办 学 听 考 画 算 排 录 填 选 修 返 回 组 播 制") => "chóng",

        // To count.
        '数' if p.precedes("一 了 到 完 数 着 过 钱 人 星 羊 不 得 出 清 下") => "shǔ",
        '数' if p.follows("帮我 我 你 他 来 去 给我") && !p.ends() => "shǔ",

        // To carry on the back.
        '背' if p.follows("的 后 驼") => "bèi",
        '背' if p.precedes("着 上 起 包 书包 孩子 了个 了一个 债 黑锅 锅") => "bēi",

        // A holiday: 请两天假.
        '假' if p.follows("天 周 月 的年 星期 小时") || p.recently(6, "请放休批") => "jià",

        // To plant.
        '种' if p.precedes("了 着 树 花 菜 地 田 在 过 上 下 满 草 豆 瓜 水稻 植 粮 茶 出 的 些 什么") && !p.counts() => "zhòng",
        '种' if p.ends() && p.previous_is(&["d", "v", "r"]) && !p.counts() => "zhòng",

        '只' if p.follows("这 那") && p.precedes("是 有 能 会 要 不过") => return None,
        '只' if p.counts() => "zhī",

        '好' if p.precedes("学 奇 客 动 胜 战 色 酒 赌 斗") && !p.follows("很 真 太 不 最 更") => "hào",

        // "As", "to be": 选为, 作为, 为三十米.
        '为' if p.follows("成 认 以 作 称 视 分 变 改 名 定 设 评 选 译 转 化 列 更 誉 约 仅 最 极 尤 均 高 宽 长 积 度 量 数 率 径 即 则 皆 实 是 者 封 任 升 立 命 合 总 人 口 号 间 期 日 时 别 者 身 型 色 分别 大多 主要") => "wéi",
        '为' if p.previous_is(&["v"]) => "wéi",
        '为' if p.next_is(&["m"]) || p.ends() => "wéi",
        '为' if p.next_is(&["r"]) => "wèi",
        '为' if p.recently(8, "以") && !p.verb_follows() => "wéi",
        '为' if p.soon(12, "所") => "wéi",
        '为' if !p.verb_follows() => "wéi",

        '差' if p.follows("时 温 误 逆 顺 落 偏 价 反 色 视 之") => "chā",
        '差' if p.follows("出 公 钦") => "chāi",

        // Turns what comes before into "-ly".
        '地' if p.ends() => "dì",
        '地' if p.previous_repeats() => "de",
        '地' if p.previous_is(&["d", "a", "z", "i", "l", "o"]) && p.previous().chars().count() > 1 => "de",
        '地' if (p.previous_is(&["v", "m", "b"]) || p.follows("心")) && p.previous().chars().count() > 1 && p.next_is(&["v", "d", "p", "a"]) => "de",

        '觉' if p.follows("睡 睡个 一 一个 个 这 午 懒 睡了 好") => "jiào",

        '乐' if p.follows("奏 音 器 声 配") => "yuè",

        '调' if p.precedes("到 走 去 离 查 取 任 派 兵 岗 往 动 换 回 来 职") => "diào",
        '调' if p.ends() && p.previous_is(&["n", "a"]) => "diào",

        '空' if p.follows("有 没 没有 抽 有没有 得 有点 的") && !p.precedes("的") && (p.ends() || p.precedes("吗 吧 时 再 来 就 啊 了 呢 去 一起 陪 嘛 聊")) => "kòng",

        '当' if p.recently(6, "把") || p.precedes("成 真 回事 一回事 耳边风") => "dàng",

        '量' if p.precedes("一下 一量 了 体温 血压 身高 出 着 过 完 尺寸 腰围 得") => "liáng",
        '处' if p.precedes("于 在 以 死 罚 分 决") => "chǔ",
        '传' if p.follows("自 外 列 正 别 评") => "zhuàn",
        '弹' if p.precedes("琴 吉他 钢琴 古筝 琵琶 贝斯 了 着 奏 得 一 唱 出 起 开 过") => "tán",
        '曲' if p.follows("弯 弯弯") => "qū",
        '朝' if p.follows("今 明 一 有") && p.ends() => "zhāo",
        '转' if p.recently(6, "绕围") || p.precedes("圈 一圈 来转去 悠 转 着圈 个不停 个圈 了一圈 了几圈") => "zhuàn",
        '相' if p.follows("照 照张 张 长 亮 真 洋 首 丞 宰 外 卖") && !p.precedes("互 信 关 处 见 对 同") => "xiàng",

        // To fall over, rather than to pour or "actually".
        '倒' if p.precedes("闭 下 在 塌 地 霉 了") && !p.soon(7, "水茶酒杯奶垃圾油汤") && !p.follows("给") => "dǎo",
        '倒' if p.ends() && p.previous_is(&["v", "a"]) => "dǎo",

        // Dry, rather than to do.
        '干' if p.follows("很 太 有点 有点儿 晒 擦 吹 烘 晾 风 喝 口 嘴 已经 快 葡萄 饼 比较 特别 好 还没") && (p.ends() || p.precedes("了 的 吗 吧")) => "gān",
        '干' if p.previous_is(&["n"]) && (p.ends() || p.after == "了") => "gān",
        '干' if p.precedes("杯 净 燥 脆 旱 货 巴") => "gān",

        '率' if p.precedes("领 先 队 军 众 兵 部 其 师 团 人 舰") || p.next_is(&["r"]) => "shuài",
        '炸' if p.precedes("鸡 薯 鱼 酱 油 虾 豆 丸 串 春卷 猪 排 糕 物 着吃 一下 至") => "zhá",
        '吐' if p.precedes("痰 舌 字 丝 露 气 泡 口") => "tǔ",
        '看' if p.precedes("孩子 小孩 娃 家 门 店 摊 行李 场子 东西 包") && p.recently(4, "家帮替") => "kān",
        '哄' if p.precedes("堂 笑 抢 动") => "hōng",
        '中' if p.precedes("奖 了 毒 弹 暑 枪 计 标 风 签 彩票 过") && !p.previous_is(&["n", "r"]) => "zhòng",
        '中' if p.follows("猜 打 击 射 看 选 命 考 说 投 抽 压") && p.previous().chars().count() == 1 => "zhòng",
        '更' if p.follows("三 五 半夜三 打") => "gēng",
        '将' if p.follows("大 上 中 少 名 老 武 猛 主 一名") && !p.verb_follows() => "jiàng",
        '系' if p.precedes("鞋带 领带 上 好 着 紧 安全带 围巾 扣子 了个") => "jì",
        '散' if p.precedes("文 装 户 漫 落 乱 架") => "sǎn",
        '冲' if p.precedes("着 我 他 你 她") => "chòng",
        '折' if p.counts() => "zhé",
        '卷' if p.counts() || p.follows("试 答 上 下 全") => "juàn",
        '载' if p.counts() => "zǎi",
        '扎' if p.precedes("头发 辫子 马尾") => "zā",
        '场' if p.follows("一") && p.precedes("雨 大雨 病 大病 雪 大雪 梦 空") => "cháng",
        '片' if p.follows("唱 相 影") => "piān",
        '大' if p.precedes("夫") => "dài",
        '令' if p.counts() => "lǐng",
        '血' if p.follows("流 流了 出 吐 点 滴") => "xiě",
        '盛' if p.precedes("饭 汤 菜 满 着 了 一碗 碗 好") => "chéng",
        '缝' if p.follows("门 墙 条 裂 道") => "fèng",
        '铺' if p.follows("床 店 当 上 下") => "pù",
        '划' if p.precedes("船 算 破 伤 了 桨 水 开 过") => "huá",
        '担' if p.counts() || p.follows("重") => "dàn",
        '都' if p.precedes("城 市") || p.follows("首 古 迁 建 定 京 国 新") => "dū",
        '教' if p.follows("佛 道 宗 传 国 新 旧 请 基督") => "jiào",
        '分' if p.follows("水 养 成 部 充 过 身 缘 辈 情") => "fèn",
        '间' if p.precedes("隔 接 谍 断 或 歇") => "jiàn",
        '少' if p.follows("老 阔 年") => "shào",
        '几' if p.precedes("乎") => "jī",
        '应' if p.follows("回 反 响 答 供 相 适 对 效 感 呼") || p.precedes("邀 用 聘 付 对 战 试") => "yìng",
        '没' if p.follows("淹 沉 出 埋 吞 湮") || p.precedes("收 落") => "mò",
        '与' if p.precedes("会 赛") => "yù",
        '要' if p.precedes("求 挟") => "yāo",
        '累' if p.precedes("计 积") => "lěi",
        _ => return None,
    };
    Some(reading)
}

/// How a longer word reads, for the few whose first reading in the dictionary is often wrong.
fn word_reading(words: &[Word], at: usize) -> Option<&'static str> {
    match words[at].text {
        // Carrying something; 背着我 "behind my back" is bèi zhe.
        "背着" if !words.get(at + 1).is_some_and(|w| has_tag(*w, &["r"])) => Some("bēi zhe"),
        _ => None,
    }
}

/// Whether 一行 is "one line" (yī háng), which the dictionary only has as two words, and not "a party
/// of travellers" (yī xíng).
pub fn is_one_line(after: &str) -> bool {
    ["字", "代码", "诗", "文字", "小字", "大字", "泪", "树", "数据"].iter().any(|s| after.starts_with(s))
}
