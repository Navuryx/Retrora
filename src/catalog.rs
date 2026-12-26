//! Game identity, remote catalogue entries, and Fortnite version/season parsing.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Pc,
    Xbox,
    Xbox360,
    Ps4,
    Ps5,
    Switch,
    Ios,
    Android,
}

impl Platform {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_uppercase().as_str() {
            "WIN" | "WINDOWS" | "PC" => Some(Self::Pc),
            "XB1" | "XSX" | "XBOX" => Some(Self::Xbox),
            "XBOX360" | "XBOX 360" | "X360" => Some(Self::Xbox360),
            "PS4" => Some(Self::Ps4),
            "PS5" => Some(Self::Ps5),
            "SWITCH" => Some(Self::Switch),
            "IOS" => Some(Self::Ios),
            "ANDROID" => Some(Self::Android),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildPlatform {
    #[default]
    Windows,
    MacOs,
    Linux,
    Android,
    Ios,
    XboxOne,
    XboxSeries,
    Xbox360,
    Ps4,
    Ps5,
    Switch,
    Console,
}

impl BuildPlatform {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "pc" | "win" | "windows" | "win64" => Some(Self::Windows),
            "mac" | "macos" | "mac_os" | "osx" => Some(Self::MacOs),
            "linux" => Some(Self::Linux),
            "ios" | "iphone" | "ipad" => Some(Self::Ios),
            "android" => Some(Self::Android),
            "xb1" | "xbox" | "xboxone" | "xbox_one" => Some(Self::XboxOne),
            "xsx" | "xboxseries" | "xbox_series" | "xbox_series_x" | "xbox_series_s" => Some(Self::XboxSeries),
            "x360" | "xbox360" | "xbox_360" => Some(Self::Xbox360),
            "ps4" | "playstation_4" => Some(Self::Ps4),
            "ps5" | "playstation_5" => Some(Self::Ps5),
            "switch" => Some(Self::Switch),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Game {
    Fortnite,
    Roblox,
}

impl Game {
    pub fn name(self) -> &'static str {
        match self {
            Game::Fortnite => "Fortnite",
            Game::Roblox => "Roblox",
        }
    }

    /// What this game's builds are grouped by, for filter headings and column labels.
    ///
    /// Roblox has no seasons, so its clients are grouped by era - the year, and which part
    /// of it - which is how the archives label them.
    pub fn grouping_label(self) -> &'static str {
        match self {
            Game::Fortnite => "SEASON",
            Game::Roblox => "ERA",
        }
    }
}

/// A build offered by one of the online archives.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteBuild {
    pub game: Game,
    #[serde(default)]
    pub platform: BuildPlatform,
    /// Build string as the archive spells it, e.g. `1.7.2-CL-3700114`.
    pub name: String,
    /// Normalised season, e.g. `Chapter 1 · Season 1`.
    pub season: String,
    pub date: String,
    pub engine: String,
    /// Every host that carries this build, most reliable first.
    ///
    /// Archives mirror each other heavily, and mirrors die constantly: of the four links
    /// the aggregate archive lists for 1.7.2, two now serve HTML or time out. Keeping them
    /// all lets the downloader fall through to the next one.
    pub mirrors: Vec<String>,
    /// Which archive the row came from, so the UI can credit it.
    pub source: String,
}

impl RemoteBuild {
    /// The first mirror, or an empty string when there are none.
    pub fn url(&self) -> &str {
        self.mirrors.first().map(String::as_str).unwrap_or("")
    }

    /// What this build is grouped and filtered under.
    ///
    /// Fortnite has seasons. Roblox has none, so its builds are grouped by era instead.
    ///
    /// The stored season is normalised again rather than trusted: a catalogue cached by an
    /// older version of the launcher may hold labels made by a formula that has since been
    /// corrected, and re-reading them costs nothing.
    pub fn grouping(&self) -> String {
        match self.game {
            Game::Fortnite if self.season.trim().is_empty() => "Unknown season".into(),
            Game::Fortnite => season_label(&self.season),
            // The `season` field on a Roblox row is the name of the archive it came from,
            // which is the same string for every row and so groups nothing.
            Game::Roblox => roblox_group(&self.name, &self.date),
        }
    }
}

/// Which part of a year a Roblox client is from.
///
/// The revival archives tag clients `2016E` / `2016M` / `2016L`, and that tag is the
/// closest thing Roblox has to a Fortnite season: a client is known by roughly when it was
/// current, because there is no marketing name to use instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EraPart {
    Early,
    Mid,
    Late,
}

impl EraPart {
    fn from_tag(c: char) -> Option<Self> {
        match c.to_ascii_uppercase() {
            'E' => Some(Self::Early),
            'M' => Some(Self::Mid),
            'L' => Some(Self::Late),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Early => "Early",
            Self::Mid => "Mid",
            Self::Late => "Late",
        }
    }
}

/// When a Roblox client is from: a year, and the part of it when known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RobloxEra {
    pub year: u16,
    pub part: Option<EraPart>,
}

impl RobloxEra {
    /// Reads an era out of a build or folder name: `2016E`, `2011`, `Roblox 2009L`.
    ///
    /// Only years Roblox has actually existed in are accepted, so a version number like
    /// `0.3.368.0` or a stray `2048` in a filename is not mistaken for one.
    pub fn parse(text: &str) -> Option<Self> {
        let chars: Vec<char> = text.chars().collect();
        for (i, window) in chars.windows(4).enumerate() {
            if !window.iter().all(char::is_ascii_digit) {
                continue;
            }
            // A longer run of digits is a version or an id, not a year.
            let before_is_digit = i > 0 && chars[i - 1].is_ascii_digit();
            let after = chars.get(i + 4).copied();
            if before_is_digit || after.is_some_and(|c| c.is_ascii_digit()) {
                continue;
            }
            let year: u16 = window.iter().collect::<String>().parse().ok()?;
            if !(2004..=2030).contains(&year) {
                continue;
            }
            return Some(Self { year, part: after.and_then(EraPart::from_tag) });
        }
        None
    }

    pub fn label(self) -> String {
        match self.part {
            Some(part) => format!("{} · {}", self.year, part.name()),
            None => self.year.to_string(),
        }
    }
}

/// The era label for a Roblox build, or a stand-in when the name does not carry one.
pub fn roblox_era_label(name: &str) -> String {
    RobloxEra::parse(name).map(RobloxEra::label).unwrap_or_else(|| "Unknown era".into())
}

/// The era a Roblox build is grouped under.
///
/// An explicit tag in the name (`2016E`) is the most precise thing an archive says, so it
/// wins. Failing that the release date gives the year - and only the year: a date carries
/// no early/mid/late tag, and inventing where those boundaries fall would be a guess that
/// looks like data.
///
/// Modern builds are named `version-<16 hex digits>`, and a hash can contain a run of four
/// digits that happens to read as a year (`…b2019c…`). Those names are never searched for
/// an era, only their date is.
pub fn roblox_group(name: &str, date: &str) -> String {
    let named = !name.trim().to_ascii_lowercase().starts_with("version-");
    if named {
        if let Some(era) = RobloxEra::parse(name) {
            return era.label();
        }
    }
    match RobloxEra::parse(date) {
        Some(era) => era.year.to_string(),
        None => "Unknown era".into(),
    }
}

/// Parsed form of a Fortnite build string such as `1.7.2-CL-3700114`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    /// The `CL-####` number, when the archive records one.
    pub cl: Option<u64>,
}

impl std::fmt::Display for BuildVersion {
    /// The dotted version, and nothing else.
    ///
    /// **`Display` exists so no player-facing message has to reach for `{:?}`.** It did exactly
    /// that: `host_patch.rs` wrote `no crash fix is known for BuildVersion { major: 1, minor: 8,
    /// patch: 1, cl: Some(3729133) }` into a note that ends up on the launcher's status line. That
    /// is a Rust struct literal shown to a player.
    ///
    /// **`cl` is deliberately left out.** It is a build number, not a version, and this repo has
    /// already been bitten by exactly that confusion - `catalog::BuildVersion::parse` once read a
    /// bare `CL-3729133` as major version 3729133. A status line saying `1.8.1 CL-3729133` invites
    /// the same mistake. Where the `CL-` number is wanted, it is written out on purpose.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl BuildVersion {
    /// The dotted version and the `CL-` number, for a message that is *about* the build number.
    ///
    /// Never the default way to show a version - see [`std::fmt::Display`] - but the client's own
    /// logs use this shape, so a message quoting one wants to match it.
    pub fn with_cl(self) -> String {
        match self.cl {
            Some(cl) => format!("{self} (CL-{cl})"),
            None => self.to_string(),
        }
    }

    /// Reads the leading `major.minor.patch` and any `CL-` number out of a build string.
    ///
    /// Handles the shapes the archives actually use: `1.7.2-CL-3700114`,
    /// `12.00-CL-N/A`, `5.00-CL-4204761`, and pre-BR oddities like `OT6.5-CL-2870186`.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        // Everything before the first `-CL-`/`-cl-` marker is the dotted number.
        let head = s
            .split_once("-CL-")
            .or_else(|| s.split_once("-cl-"))
            .map(|(h, _)| h)
            .unwrap_or(s);

        // Skip a leading tag such as `OT` in `OT6.5-CL-...`.
        let digits_at = head.char_indices().find(|(_, c)| c.is_ascii_digit())?.0;
        let nums: Vec<u32> = head[digits_at..]
            .split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .map(|p| p.parse().unwrap_or(0))
            .collect();
        if nums.is_empty() {
            return None;
        }

        let cl = s
            .split_once("-CL-")
            .or_else(|| s.split_once("-cl-"))
            .and_then(|(_, tail)| tail.split_whitespace().next())
            .and_then(|t| t.parse::<u64>().ok());

        Some(Self {
            major: nums[0],
            minor: *nums.get(1).unwrap_or(&0),
            patch: *nums.get(2).unwrap_or(&0),
            cl,
        })
    }

    /// The parts that identify a version, for comparing two of them for equality of meaning.
    ///
    /// Public because a caller holding a `BuildVersion` has no other way to ask whether it is the
    /// same build as another without field-by-field comparison, and reading back a printed version
    /// is exactly that check.
    pub fn key(&self) -> (u32, u32, u32, u64) {
        (self.major, self.minor, self.patch, self.cl.unwrap_or(0))
    }

    /// The version back in the `major.minor.patch-CL-nnnnnnn` form the archives use.
    ///
    /// Round-trips through [`BuildVersion::parse`], which is the point: a string that cannot be
    /// read back is not a version, and a stored version that cannot be read back is worse than
    /// an absent one because it looks like an answer. `1.11-CL-3807424` parses to the same
    /// `BuildVersion` this prints, whereas `CL-3807424` parses to major 3807424 - so this is
    /// what a detected build's version string has to look like for anything downstream to
    /// classify it.
    pub fn to_version_string(&self) -> String {
        let base = format!("{}.{}.{}", self.major, self.minor, self.patch);
        match self.cl {
            Some(cl) => format!("{base}-CL-{cl}"),
            None => base,
        }
    }
}

impl PartialOrd for BuildVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BuildVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

/// Turns an archive's season heading into a consistent label.
///
/// Handles the three spellings the archives use: `Season 3`, `Season X/10` (Chapter 1
/// Season 10), `Chapter 2 - Season 1`, and `Pre-Battle Royale`. Anything unrecognised
/// is passed through, so `Online Testing` still shows up as itself.
pub fn season_label(heading: &str) -> String {
    let h = heading.trim();
    let lower = h.to_ascii_lowercase();
    if lower.contains("pre-battle") || lower.contains("pre season") || lower.contains("pre-season") {
        return "Pre-Battle Royale (Alpha / Save the World)".into();
    }

    // Two headings the archives spell without a season number.
    if lower.contains("season og") {
        return "Chapter 4 · Season OG".into();
    }
    if lower.contains("remix") {
        return "Chapter 2 · Remix".into();
    }

    // `Chapter N` and `Season N` may both appear; the explicit chapter wins. An archive
    // that headed a section with just `4` or `19` means the season of that number.
    let stated_chapter = number_after(&lower, "chapter");
    let Some(season) = number_after(&lower, "season").or_else(|| h.parse::<u32>().ok()) else {
        return h.to_string();
    };

    if season == 0 {
        return "Chapter 1 · Season 0 & 1".into();
    }
    match stated_chapter {
        // Some archives write both the chapter and the global season number (e.g. "Chapter 2 - Season 12").
        Some(2) if (11..=18).contains(&season) => global_season(season),
        Some(3) if (19..=22).contains(&season) => global_season(season),
        Some(4) if (23..=26).contains(&season) => global_season(season),
        Some(5) if (28..=31).contains(&season) => global_season(season),
        // The season number is already relative to the chapter it names.
        Some(chapter) => format!("Chapter {chapter} · Season {season}"),
        None => global_season(season),
    }
}

/// Names a season from its global number, where season 11 is Chapter 2 Season 1.
///
/// Chapters are not ten seasons long, which is what the first version of this assumed: it
/// divided by ten, so season 19 came out as `Chapter 2 · Season 9` and season 20 as
/// `Chapter 2 · Season 10`, neither of which exists. The boundaries below are the real
/// ones. Past the last one that is settled the number is kept as it is: a made-up chapter
/// heading would look authoritative, and a wrong one would file builds under a season
/// they are not from.
fn global_season(n: u32) -> String {
    let (chapter, season) = match n {
        1..=10 => (1, n),
        11..=18 => (2, n - 10),
        19..=22 => (3, n - 18),
        23..=26 => (4, n - 22),
        27 => return "Chapter 4 · Season OG".into(),
        28..=31 => (5, n - 27),
        32 => return "Chapter 2 · Remix".into(),
        _ => return format!("Season {n}"),
    };
    format!("Chapter {chapter} · Season {season}")
}

// ---------------------------------------------------------------------------
// F9: searching and sorting the catalogue
//
// All pure functions over a slice, so the Browse page can call them and the tests can call them too.
// Three things in the real data shaped this, and all three would have produced a list that looks
// broken rather than one that is wrong in an obvious way:
//
//   * **`date` is empty for 840 of the 927 cached rows.** Sorting by date and putting the blanks
//     first would fill the screen with unknown dates above the two rows that have one, so blanks sort
//     last - always, whatever the direction.
//   * **`engine` has six shapes**: `4.3.0`, `0.6.5`, `UE4.21-4`, `UE4.19-3`, and empty for 456 of 927.
//     An exact filter would match almost nothing, so it is a normalised substring.
//   * **`name` is not always a version**: `++Fortnite+Release-4.3-CL-4095745`, `0.6.5OT`, `1.1 OT11`.
//     So a version has to be found *inside* the name, and the CL number has to be rejected rather
//     than preferred - which is the same trap as `looks_like_version`, from the other direction.
// ---------------------------------------------------------------------------

/// What the Browse page is asking for. Every field is optional and they combine with AND.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogueFilter {
    pub game: Option<Game>,
    /// A grouping label, matched exactly - these come from [`groupings`] so they are not free text.
    pub grouping: Option<String>,
    /// An engine, matched loosely; see [`engine_matches`].
    pub engine: Option<String>,
    /// Free text. Every whitespace-separated term must appear somewhere in the row.
    pub text: String,
}

/// The order the Browse list can be put in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Grouping,
    Date,
    Version,
    Name,
}

/// A dotted number inside a row's name, preferring one that is a version rather than a build number.
///
/// The name is not a version: `++Fortnite+Release-4.3-CL-4095745` has two dotted numbers in it and
/// the second is the build number. Taking the first would be right here and wrong for a name that
/// leads with the CL, so a candidate whose major is in the thousands is rejected outright - **no
/// Fortnite release has a major anywhere near a build number**, which is the same bound
/// `detect::looks_like_version` uses and for the same reason.
///
/// Returns `None` when nothing plausible is there, which is a real case: `name` values like
/// `RobloxPlayer` carry no version at all.
pub fn row_version(name: &str) -> Option<BuildVersion> {
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        // A dotted run: digit(s) . digit(s) [. digit(s)]
        if i >= bytes.len() || bytes[i] != b'.' {
            continue;
        }
        let mut j = i + 1;
        let minor_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == minor_start {
            continue;
        }
        let mut end = j;
        let mut patch = 0u32;
        if j < bytes.len() && bytes[j] == b'.' {
            let mut k = j + 1;
            let patch_start = k;
            while k < bytes.len() && bytes[k].is_ascii_digit() {
                k += 1;
            }
            if k > patch_start {
                patch = name[patch_start..k].parse().unwrap_or(0);
                end = k;
            }
        }
        // Built from the parts already scanned rather than re-parsing the slice: `BuildVersion::parse`
        // would throw away the `8.01` -> `8.1` distinction anyway, and doing it twice invites the
        // two paths to disagree.
        let major: u32 = name[start..i].parse().ok()?;
        let minor: u32 = name[i + 1..j].parse().ok()?;
        let candidate = BuildVersion { major, minor, patch, cl: None };
        // No Fortnite release has a major anywhere near a build number, so a four-digit one here is
        // the `CL-` half of the name and not a version.
        if candidate.major <= 999 {
            return Some(candidate);
        }
        i = end.max(i + 1);
    }
    None
}

/// Whether a row's engine string satisfies what the reader typed.
///
/// Normalised substring, because the archive writes six different shapes and an equality test would
/// match almost nothing: `4.19` matches `UE4.19-3`, and `ue4.21` matches `UE4.21-4`. A leading `UE`
/// on either side is dropped so the two spellings meet.
pub fn engine_matches(want: &str, have: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().to_ascii_lowercase();
        s.strip_prefix("ue").unwrap_or(&s).to_string()
    };
    let want = norm(want);
    let have = norm(have);
    !want.is_empty() && have.contains(&want)
}

/// Split a search box's contents into the terms that must all match.
///
/// A run inside double quotes is one term, so `"season 1"` is a phrase. An unterminated quote takes
/// the rest of the line, because refusing to search at all over a missing quote is worse than
/// searching for a slightly longer phrase.
fn search_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        if rest.starts_with('"') {
            match rest[1..].find('"') {
                Some(end) => {
                    terms.push(rest[1..1 + end].to_ascii_lowercase());
                    rest = rest[end + 2..].trim_start();
                }
                None => {
                    terms.push(rest[1..].to_ascii_lowercase());
                    rest = "";
                }
            }
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let word = &rest[..end];
            // A word that opens a quote starts a phrase from there on.
            if word == "\"" {
                rest = &rest[1..];
                continue;
            }
            terms.push(word.to_ascii_lowercase());
            rest = rest[end..].trim_start();
        }
    }
    terms.retain(|t| !t.is_empty());
    terms
}

/// The rows that satisfy the filter, in the order they came in.
///
/// **Terms combine with AND, and a quoted run is one term.** Typing `season 1` as two bare words
/// matches `Chapter 1 · Season 2` too - both words are in it - which looks wrong to anyone. Typing
/// `"season 1"` asks for the phrase and behaves. That is the same rule a search box uses, and it is
/// why the phrase form exists rather than the whole query being treated as one string.
pub fn filter<'a>(rows: &'a [RemoteBuild], f: &CatalogueFilter) -> Vec<&'a RemoteBuild> {
    let terms = search_terms(&f.text);
    rows.iter()
        .filter(|r| {
            if let Some(game) = f.game {
                if r.game != game {
                    return false;
                }
            }
            if let Some(grouping) = &f.grouping {
                if &r.grouping() != grouping {
                    return false;
                }
            }
            if let Some(engine) = &f.engine {
                if !engine_matches(engine, &r.engine) {
                    return false;
                }
            }
            if terms.is_empty() {
                return true;
            }
            // Every term, anywhere in the row. AND rather than OR: someone typing "1.11 chapter 2"
            // means both, and OR would hand them everything that matches either.
            let haystack = format!(
                "{} {} {} {} {}",
                r.name,
                r.season,
                r.source,
                r.engine,
                r.url()
            )
            .to_ascii_lowercase();
            terms.iter().all(|t| haystack.contains(t))
        })
        .collect()
}

/// A date as a sortable key. `None` when there is not one.
///
/// The archive's dates are not one format, so only a leading `YYYY-MM-DD` is read, and it is read
/// from **bytes** rather than by slicing the `str`: a date field that is not ASCII would otherwise
/// panic on a non-character-boundary slice. A row whose date is a month name or empty sorts as
/// undated rather than being guessed at.
fn date_key(date: &str) -> Option<(u32, u32, u32)> {
    let b = date.trim().as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<u32> {
        let s = b.get(r)?;
        if !s.iter().all(|c| c.is_ascii_digit()) {
            return None;
        }
        std::str::from_utf8(s).ok()?.parse().ok()
    };
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    (month >= 1 && month <= 12 && day >= 1 && day <= 31).then_some((year, month, day))
}

/// Put the rows in order.
///
/// **Rows with no date always sort last**, in both directions. 840 of 927 have none, so sorting them
/// into the sequence by treating the blank as "very old" or "very new" fills the list with rows whose
/// position is an artefact of a missing field.
pub fn sort(rows: &mut [RemoteBuild], by: SortBy) {
    match by {
        SortBy::Grouping => rows.sort_by(|a, b| {
            group_sort_key(&a.grouping()).cmp(&group_sort_key(&b.grouping()))
        }),
        SortBy::Name => rows.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())),
        SortBy::Version => rows.sort_by(|a, b| {
            // A row with no version in its name sorts last rather than being treated as 0.0.0,
            // which would file every nameless row above every real one.
            match (row_version(&a.name), row_version(&b.name)) {
                (Some(x), Some(y)) => y.cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        }),
        SortBy::Date => rows.sort_by(|a, b| match (date_key(&a.date), date_key(&b.date)) {
            (Some(x), Some(y)) => y.cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }),
    }
}

/// Whether a catalogue row is something the player already has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    /// A build with this version is installed.
    Installed,
    /// Not installed, and there is somewhere to get it.
    Available,
    /// Not installed, and the row carries no mirror - so it cannot be downloaded at all.
    ///
    /// Distinct from [`Availability::Available`] on purpose: mirrors die constantly, and a row that
    /// looks the same as a downloadable one until you press it is a dead end with a button on it.
    NotDownloadable,
}

/// Whether a catalogue row is installed, given `(version, folder)` for what is on disk.
///
/// Matched on the parsed version rather than on the strings, because the two sides spell it
/// differently: the library records `1.11-CL-3807424` and the catalogue row says `1.11`. The folder
/// is a second chance for the rows whose name carries no parseable version, which is a real case -
/// the installed OT build's version is the string `unknown`.
pub fn availability(remote: &RemoteBuild, installed: &[(String, String)]) -> Availability {
    let wanted = row_version(&remote.name);
    let hit = installed.iter().any(|(version, folder)| {
        match (row_version(version), &wanted) {
            (Some(have), Some(want)) => want.key() == have.key(),
            // The installed build's stored version is unusable - which is a real case, the OT build's
            // is the string `unknown`. The folder is then the only thing left, and the version is
            // read out of *that* rather than the folder being matched as a string: the two sides
            // spell it differently (`0.6.5 OT` on disk, `0.6.5OT` in the catalogue), so a substring
            // test fails on the space alone.
            (None, Some(want)) => row_version(folder).is_some_and(|f| f.key() == want.key()),
            (None, None) => folder.contains(&remote.name),
            // The row has no version to look for, so nothing can match it.
            (Some(_), None) => false,
        }
    });
    if hit {
        return Availability::Installed;
    }
    if remote.mirrors.is_empty() {
        Availability::NotDownloadable
    } else {
        Availability::Available
    }
}

/// One row per grouping, the newest version in each.
///
/// "Newest" by parsed version, with undated and unversioned rows losing to anything that has one -
/// otherwise a row called `RobloxPlayer` would win its grouping by being the only thing in it.
pub fn newest_per_grouping(rows: &[RemoteBuild]) -> Vec<RemoteBuild> {
    let mut best: Vec<(String, RemoteBuild)> = Vec::new();
    for row in rows {
        let key = row.grouping();
        let candidate = row_version(&row.name);
        match best.iter_mut().find(|(k, _)| *k == key) {
            None => best.push((key, row.clone())),
            Some((_, held)) => {
                let incumbent = row_version(&held.name);
                let better = match (candidate, incumbent) {
                    (Some(a), Some(b)) => a.key() > b.key(),
                    (Some(_), None) => true,
                    _ => false,
                };
                if better {
                    *held = row.clone();
                }
            }
        }
    }
    best.sort_by(|a, b| group_sort_key(&a.0).cmp(&group_sort_key(&b.0)));
    best.into_iter().map(|(_, row)| row).collect()
}

/// Where a group label sorts: the order someone would list them in.
///
/// Chronological, so the pre-Battle Royale builds come first and the newest seasons last,
/// with anything unrecognised after the seasons and `Unknown` at the very end. The archive
/// order is not used: it is the order the sources happened to be read in, which is what
/// made the filter a shuffled wall.
pub fn group_sort_key(label: &str) -> (u8, u32, u32, String) {
    let lower = label.to_ascii_lowercase();
    if lower.contains("pre-battle") {
        return (0, 0, 0, String::new());
    }
    if lower.starts_with("unknown") {
        return (6, 0, 0, lower);
    }
    if let Some(era) = RobloxEra::parse(label) {
        // The label is `2016 · Early`, not the `2016E` tag, so the part is read from its
        // words; parsing it as a tag would find none and leave both halves of a year tied.
        let part = if lower.contains("early") {
            1
        } else if lower.contains("mid") {
            2
        } else if lower.contains("late") {
            3
        } else {
            0
        };
        return (1, era.year as u32, part, String::new());
    }
    match (number_after(&lower, "chapter"), number_after(&lower, "season")) {
        // OG and Remix name no season number, and sort after the numbered ones.
        (Some(chapter), season) => (2, chapter, season.unwrap_or(99), String::new()),
        (None, Some(season)) => (3, season, 0, String::new()),
        (None, None) => (4, 0, 0, lower),
    }
}

/// Every group in the catalogue for one game, each with how many builds it holds.
pub fn groupings(catalogue: &[RemoteBuild], game: Game) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for e in catalogue.iter().filter(|e| e.game == game) {
        let group = e.grouping();
        match counts.iter_mut().find(|(g, _)| *g == group) {
            Some((_, n)) => *n += 1,
            None => counts.push((group, 1)),
        }
    }
    counts.sort_by_key(|(g, _)| group_sort_key(g));
    counts
}

/// The number appearing after `word`, if there is one. Used for `Season 3` style headings.
fn number_after(lower: &str, word: &str) -> Option<u32> {
    let idx = lower.find(word)? + word.len();
    lower[idx..]
        .split(|c: char| !c.is_ascii_digit())
        .find(|p| !p.is_empty())?
        .parse()
        .ok()
}

/// Season labels for versions that are settled fact, as `(from, to exclusive, label)`.
///
/// The alternative is naming a season only from the downloaded catalogue, which leaves a
/// freshly installed build reading `Version 1.7` until the user happens to refresh it.
/// The early versions are exactly the ones people run, so they are the ones that have to
/// be right without anything downloaded.
///
/// The table stops at Chapter 2 Season 1. Later seasons are not guessed at: past that
/// point the mapping is contested often enough that inventing it would be worse than
/// deferring to the catalogue, which carries the archive's own headings.
const KNOWN_SEASONS: &[(BuildVersion, BuildVersion, &str)] = &[
        // Retrora counts seasons from zero, and deliberately not the way Epic does.
        //
        // Epic shipped 1.7.2 as Season 1 and 1.8.1 as Season 2, so a table copied from Epic's
        // headings files two different builds under one season and calls the earliest one
        // "Season 1". Retrora numbers its own: **the first season with Battle Royale in it is
        // Season 0**, and everything from 1.8 counts up from there. That gives 1.7.2 Season 0,
        // 1.8.1 Season 1, 1.11 Season 2, 3.6 Season 3, 4.5 Season 4, 5.21 Season 5 - one season
        // per installed build, which is what someone actually looks at.
        //
        // Battle Royale went live in 1.7.2, so everything before it is the pre-BR alpha /
        // Save the World era. The boundary used to be 1.4, which put 1.4 to 1.6 in with
        // Season 1 alongside 1.7.2.
        (v(0, 0, 0), v(1, 7, 0), "Pre-Battle Royale (Alpha / Save the World)"),
        (v(1, 7, 0), v(1, 8, 0), "Season 0"),
        // Season 1 is 1.8 through 1.9.1. It is tempting to start it at 1.7.2 because that is
        // where BR arrived, but that is Season 0 here - see the note above.
        (v(1, 8, 0), v(1, 10, 0), "Season 1"),
        // Season 2 is 1.10, 1.11 and the 2.x line. `1.11-CL-3807424` is its first build and
        // the first UE4.19 one; `1.10-CL-3790078` is the last UE4.16 build.
        (v(1, 10, 0), v(3, 0, 0), "Season 2"),
        (v(3, 0, 0), v(4, 0, 0), "Season 3"),
        (v(4, 0, 0), v(5, 0, 0), "Season 4"),
        (v(5, 0, 0), v(6, 0, 0), "Season 5"),
        // From Season 6 on, Epic's own names (the owner, 2026-10-31: "fix the names for the downloaded builds"; they read
        // "Version 28.1 · 28.1.0"). Rows stay contiguous, so 28.01 splits Chapter 5 Season 1 around it.
        (v(6, 0, 0), v(7, 0, 0), "Season 6"),
        (v(7, 0, 0), v(8, 0, 0), "Season 7"),
        (v(8, 0, 0), v(9, 0, 0), "Season 8"),
        (v(9, 0, 0), v(10, 0, 0), "Season 9"),
        (v(10, 0, 0), v(11, 0, 0), "Season X"),
        (v(11, 0, 0), v(12, 0, 0), "Chapter 2 Season 1"),
        (v(12, 0, 0), v(13, 0, 0), "Chapter 2 Season 2"),
        (v(13, 0, 0), v(14, 0, 0), "Chapter 2 Season 3"),
        (v(14, 0, 0), v(15, 0, 0), "Chapter 2 Season 4"),
        (v(15, 0, 0), v(16, 0, 0), "Chapter 2 Season 5"),
        (v(16, 0, 0), v(17, 0, 0), "Chapter 2 Season 6"),
        (v(17, 0, 0), v(18, 0, 0), "Chapter 2 Season 7"),
        (v(18, 0, 0), v(19, 0, 0), "Chapter 2 Season 8"),
        (v(19, 0, 0), v(20, 0, 0), "Chapter 3 Season 1"),
        (v(20, 0, 0), v(21, 0, 0), "Chapter 3 Season 2"),
        (v(21, 0, 0), v(22, 0, 0), "Chapter 3 Season 3"),
        (v(22, 0, 0), v(23, 0, 0), "Chapter 3 Season 4"),
        (v(23, 0, 0), v(24, 0, 0), "Chapter 4 Season 1"),
        (v(24, 0, 0), v(25, 0, 0), "Chapter 4 Season 2"),
        (v(25, 0, 0), v(26, 0, 0), "Chapter 4 Season 3"),
        (v(26, 0, 0), v(27, 0, 0), "Chapter 4 Season 4"),
        (v(27, 0, 0), v(28, 0, 0), "Chapter 4 Season OG"),
        // 28.01 is the Winterfest 2023 Chapter 5 Season 1 build Retrora plays (`winterfest-2023-priority`).
        (v(28, 0, 0), v(29, 0, 0), "Chapter 5 Season 1"),
        (v(29, 0, 0), v(30, 0, 0), "Chapter 5 Season 2"),
        (v(30, 0, 0), v(31, 0, 0), "Chapter 5 Season 3"),
        (v(31, 0, 0), v(32, 0, 0), "Chapter 5 Season 4"),
        (v(32, 0, 0), v(33, 0, 0), "Chapter 5 Remix"),
        (v(33, 0, 0), v(34, 0, 0), "Chapter 6 Season 1"),
        (v(34, 0, 0), v(35, 0, 0), "Chapter 6 Season 2"),
    ];

const fn v(major: u32, minor: u32, patch: u32) -> BuildVersion {
    BuildVersion { major, minor, patch, cl: None }
}

/// The settled season for a version, or `None` where the table deliberately stops.
fn known_season(version: &BuildVersion) -> Option<&'static str> {
    KNOWN_SEASONS
        .iter()
        .find(|(from, to, _)| *from <= *version && *version < *to)
        .map(|(_, _, label)| *label)
}

/// Names a local build's season.
///
/// The archive catalogue is consulted first, since it is the authority and covers the
/// seasons the table stops short of. The built-in table covers the rest, so a build is
/// named without anything having been downloaded.
pub fn season_for_version(version: &BuildVersion, catalogue: &[RemoteBuild]) -> String {
    if let Some(entry) = catalogue_entry_for(version, catalogue) {
        let normalized = season_label(&entry.season);
        // Reject impossible archive headings such as "Chapter 1 · Season 2" for a 12.x Chapter 2 build.
        if !(version.major >= 11 && normalized.starts_with("Chapter 1")) {
            return normalized;
        }
    }
    if let Some(label) = known_season(version) {
        return label.to_string();
    }
    format!("Version {}.{}", version.major, version.minor)
}

/// The newest catalogue build that is not newer than `version`.
///
/// Matches how the archive groups builds: a version between two entries takes the newest
/// one below it.
fn catalogue_entry_for<'a>(
    version: &BuildVersion,
    catalogue: &'a [RemoteBuild],
) -> Option<&'a RemoteBuild> {
    let mut best: Option<&'a RemoteBuild> = None;
    for entry in catalogue.iter().filter(|e| e.game == Game::Fortnite) {
        let Some(v) = BuildVersion::parse(&entry.name) else { continue };
        let better = match best {
            None => true,
            Some(b) => match BuildVersion::parse(&b.name) {
                Some(bv) => v > bv,
                None => true,
            },
        };
        if v <= *version && better {
            best = Some(entry);
        }
    }
    best
}

/// Every distinct grouping the catalogue knows about for one game, oldest first.
///
/// Fortnite seasons, or Roblox eras: whichever that game is grouped by.
pub fn seasons(catalogue: &[RemoteBuild], game: Game) -> Vec<String> {
    groupings(catalogue, game).into_iter().map(|(group, _)| group).collect()
}

// ---------------------------------------------------------------- F9: search and sort
//
// The fixtures use the real row shapes from the 927-row cached catalogue, because all three of the
// awkward cases are real: names that lead with `++Fortnite+Release-`, engines spelled six ways, and
// dates that are empty for 840 rows out of 927.
#[cfg(test)]
mod f9_tests {
    use super::*;

    fn row(name: &str, season: &str, date: &str, engine: &str, mirrors: usize) -> RemoteBuild {
        RemoteBuild {
            platform: BuildPlatform::Windows,
            game: Game::Fortnite,
            name: name.into(),
            season: season.into(),
            date: date.into(),
            engine: engine.into(),
            mirrors: (0..mirrors).map(|i| format!("https://example.org/{i}.zip")).collect(),
            source: "Project Reboot Builds Archive".into(),
        }
    }

    #[test]
    fn a_version_is_found_inside_a_name_and_the_build_number_is_not_preferred() {
        // The real shape: two dotted numbers, and the second is the build number.
        assert_eq!(row_version("++Fortnite+Release-4.3-CL-4095745").unwrap().major, 4);
        assert_eq!(row_version("++Fortnite+Release-4.3-CL-4095745").unwrap().minor, 3);
        assert_eq!(row_version("1.11-CL-3807424").unwrap().minor, 11);
        assert_eq!(row_version("0.6.5OT").unwrap().patch, 5);
        assert_eq!(row_version("1.1 OT11").unwrap().minor, 1);
        assert_eq!(row_version("19.10").unwrap().minor, 10);
        // A name with no version in it at all, which is a real row.
        assert_eq!(row_version("RobloxPlayer"), None);
        assert_eq!(row_version(""), None);
    }

    #[test]
    fn a_major_in_the_thousands_is_treated_as_a_build_number() {
        // The bound is what stops `CL-4095745` being read as version 4095745.0, which is the exact
        // bug `looks_like_version` exists to prevent, met from the other direction.
        assert_eq!(row_version("CL-3729133"), None);
        assert_eq!(row_version("4095745.0"), None);
        // And a leading CL number with no real version at all yields nothing rather than the CL.
        assert_eq!(row_version("++Fortnite+Release-CL-3729133"), None);
    }

    #[test]
    fn the_engine_filter_matches_across_the_six_shapes_the_archive_uses() {
        assert!(engine_matches("4.19", "UE4.19-3"));
        assert!(engine_matches("ue4.21", "UE4.21-4"));
        assert!(engine_matches("4.3.0", "4.3.0"));
        assert!(engine_matches("0.6.5", "0.6.5"));
        assert!(!engine_matches("4.19", "UE4.21-4"));
        // An empty engine on either side must not match everything.
        assert!(!engine_matches("4.19", ""));
        assert!(!engine_matches("", "UE4.19-3"));
    }

    #[test]
    fn every_search_term_has_to_match_somewhere_in_the_row() {
        let rows = vec![
            row("1.11-CL-3807424", "Chapter 1 · Season 2", "", "UE4.19-3", 2),
            row("1.7.2-CL-3700114", "Chapter 1 · Season 1", "", "UE4.15-1", 1),
            row("1.8.1-CL-3729133", "Chapter 1 · Season 1", "", "UE4.16-3", 3),
        ];
        // A quoted phrase is one term. Bare `season 1` is two terms and would match Season 2 as well,
        // because both words are in it - which is why the phrase form exists.
        let phrase =
            filter(&rows, &CatalogueFilter { text: "\"season 1\"".into(), ..Default::default() });
        assert_eq!(phrase.len(), 2, "{phrase:?}");
        assert!(phrase.iter().all(|r| r.season.contains("Season 1")), "{phrase:?}");
        // Two bare terms are AND, not OR - someone typing "1.11 chapter 2" means both.
        let two = filter(
            &rows,
            &CatalogueFilter { text: "1.11 chapter 2".into(), ..Default::default() },
        );
        assert_eq!(two.len(), 1, "{two:?}");
        assert_eq!(two[0].name, "1.11-CL-3807424");
        // An unterminated quote searches for the rest of the line rather than refusing to search.
        let loose =
            filter(&rows, &CatalogueFilter { text: "\"season 1".into(), ..Default::default() });
        assert_eq!(loose.len(), 2, "{loose:?}");
        // And the empty filter keeps everything.
        assert_eq!(filter(&rows, &CatalogueFilter::default()).len(), 3);
    }

    #[test]
    fn rows_with_no_date_sort_last_in_both_directions() {
        // 840 of the 927 real rows have an empty date. Treating the blank as "very old" would put
        // the whole catalogue above the two rows that actually say when they were.
        let mut rows = vec![
            row("a", "S", "2018-05-04", "", 1),
            row("b", "S", "", "", 1),
            row("c", "S", "2017-01-01", "", 1),
            row("d", "S", "", "", 1),
        ];
        sort(&mut rows, SortBy::Date);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["a", "c", "b", "d"], "dated rows should lead, newest first");

        // Ascending is not offered as a mode, but the rule must not depend on that: re-sorting from any
        // starting order must not float the blanks to the top. Which of the two undated rows lands
        // last is arbitrary - `sort_by` is not stable - so only their positions are checked.
        rows.reverse();
        sort(&mut rows, SortBy::Date);
        let again: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert!(
            again[..2] == ["a", "c"] && again[2..].iter().all(|n| *n == "b" || *n == "d"),
            "a blank date reached the front: {again:?}"
        );
    }

    #[test]
    fn a_date_the_archive_wrote_some_other_way_is_undated_not_misread() {
        // Only a leading YYYY-MM-DD is read. Anything else sorts as undated rather than being
        // guessed at, because a wrong date is worse than a missing one.
        assert!(date_key("2018-05-04").is_some());
        assert!(date_key("2018-13-04").is_none(), "month 13 was accepted");
        assert!(date_key("2018-05-40").is_none(), "day 40 was accepted");
        assert!(date_key("May 2018").is_none());
        assert!(date_key("").is_none());
        assert!(date_key("2018-05").is_none());
    }

    #[test]
    fn rows_with_no_version_sort_last_too() {
        let mut rows = vec![
            row("RobloxPlayer", "S", "", "", 1),
            row("1.7.2", "S", "", "", 1),
            row("++Fortnite+Release-4.3-CL-4095745", "S", "", "", 1),
        ];
        sort(&mut rows, SortBy::Version);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["++Fortnite+Release-4.3-CL-4095745", "1.7.2", "RobloxPlayer"],
            "newest first, and the versionless row last rather than treated as 0.0.0"
        );
    }

    #[test]
    fn installed_is_matched_on_the_parsed_version_not_on_the_two_spellings() {
        // The library records `1.11-CL-3807424`; the catalogue row says `1.11`. String equality says
        // no, which would make an installed build look available to download again.
        let remote = row("1.11", "Chapter 1 · Season 2", "", "", 2);
        let installed = vec![("1.11-CL-3807424".to_string(), r"C:\builds\Build 1.11".to_string())];
        assert_eq!(availability(&remote, &installed), Availability::Installed);
        // And the other way round.
        let remote2 = row("++Fortnite+Release-1.7.2-CL-3700114", "Chapter 1 · Season 1", "", "", 2);
        let installed2 = vec![("1.7.2".to_string(), r"C:\builds\Build 1.7.2".to_string())];
        assert_eq!(availability(&remote2, &installed2), Availability::Installed);
    }

    #[test]
    fn a_row_with_no_mirror_is_not_the_same_as_one_that_can_be_downloaded() {
        // Mirrors die constantly. A dead row that looks available until you press it is a dead end
        // with a button on it.
        let dead = row("9.9.9", "Chapter 1 · Season 9", "", "", 0);
        assert_eq!(availability(&dead, &[]), Availability::NotDownloadable);
        let live = row("9.9.9", "Chapter 1 · Season 9", "", "", 1);
        assert_eq!(availability(&live, &[]), Availability::Available);
    }

    #[test]
    fn an_install_with_an_unusable_version_is_still_recognised_by_its_folder() {
        // The installed OT build's stored version is the string `unknown`, so the version half of
        // the match cannot work and the folder name is the only thing left.
        let remote = row("0.6.5OT", "Pre-Battle Royale (Alpha / Save the World)", "", "", 1);
        let installed = vec![("unknown".to_string(), r"C:\builds\0.6.5 OT".to_string())];
        assert_eq!(availability(&remote, &installed), Availability::Installed);
    }

    #[test]
    fn newest_per_grouping_keeps_the_highest_version_in_each() {
        let rows = vec![
            row("1.7.2-CL-3700114", "Chapter 1 · Season 1", "", "", 1),
            row("1.9.1", "Chapter 1 · Season 1", "", "", 1),
            row("1.8.1-CL-3729133", "Chapter 1 · Season 1", "", "", 1),
            row("1.11-CL-3807424", "Chapter 1 · Season 2", "", "", 1),
            row("3.6-CL-4019403", "Chapter 1 · Season 3", "", "", 1),
        ];
        let newest = newest_per_grouping(&rows);
        let names: Vec<&str> = newest.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["1.9.1", "1.11-CL-3807424", "3.6-CL-4019403"], "{names:?}");
    }

    #[test]
    fn a_versionless_row_never_wins_its_grouping() {
        // Otherwise the only row in a grouping that has no version in its name would be returned as
        // that grouping's newest, which is not what "newest" means.
        let rows = vec![
            row("RobloxPlayer", "Pre-Battle Royale (Alpha / Save the World)", "", "", 1),
            row("1.1 OT11", "Pre-Battle Royale (Alpha / Save the World)", "", "", 1),
        ];
        let newest = newest_per_grouping(&rows);
        assert_eq!(newest.len(), 1);
        assert_eq!(newest[0].name, "1.1 OT11");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_service_platform_strings() {
        assert_eq!(Platform::parse("WIN"), Some(Platform::Pc));
        assert_eq!(Platform::parse("XB1"), Some(Platform::Xbox));
        assert_eq!(Platform::parse("PS4"), Some(Platform::Ps4));
        assert_eq!(Platform::parse("PS5"), Some(Platform::Ps5));
        assert_eq!(Platform::parse("SWITCH"), Some(Platform::Switch));
        assert_eq!(Platform::parse("android"), Some(Platform::Android));
    }

    #[test]
    fn reads_the_era_tags_the_roblox_archives_use() {
        assert_eq!(roblox_era_label("2016E"), "2016 · Early");
        assert_eq!(roblox_era_label("2011L"), "2011 · Late");
        assert_eq!(roblox_era_label("2008M"), "2008 · Mid");
        // A bare year is still an era, just a less precise one.
        assert_eq!(roblox_era_label("Roblox 2009"), "2009");
        assert_eq!(roblox_era_label("client-2013l-final"), "2013 · Late");
    }

    /// A version number must not be read as a year, or every modern client would be
    /// labelled with whatever four digits happened to appear in its build string.
    #[test]
    fn version_numbers_are_not_mistaken_for_eras() {
        assert_eq!(roblox_era_label("0.3.368.0"), "Unknown era");
        assert_eq!(roblox_era_label("version-4b2a91ce77d3"), "Unknown era");
        // Digits either side of a run mean it is an identifier, not a year.
        assert_eq!(roblox_era_label("120160"), "Unknown era");
        assert_eq!(roblox_era_label("1999"), "Unknown era");
        assert_eq!(roblox_era_label("2099"), "Unknown era");
    }

    fn row(game: Game, name: &str, season: &str, date: &str) -> RemoteBuild {
        RemoteBuild {
            platform: BuildPlatform::Windows,
            game,
            name: name.into(),
            season: season.into(),
            date: date.into(),
            engine: String::new(),
            mirrors: vec![],
            source: String::new(),
        }
    }

    /// The bare `4`, `8`, `19` chips: an archive heading that is only a number means the
    /// season of that number, and has to land in the same group as the spelled-out one.
    #[test]
    fn a_bare_season_number_folds_into_the_real_season() {
        assert_eq!(season_label("4"), "Chapter 1 · Season 4");
        assert_eq!(season_label("10"), "Chapter 1 · Season 10");
        assert_eq!(season_label("11"), season_label("Chapter 2 - Season 1"));
        assert_eq!(season_label("18"), "Chapter 2 · Season 8");
    }

    /// The old formula divided by ten, which is how a season 19 build came to be filed as
    /// `Chapter 2 · Season 9` - a season that does not exist.
    #[test]
    fn chapters_are_not_ten_seasons_long() {
        assert_eq!(season_label("19"), "Chapter 3 · Season 1");
        assert_eq!(season_label("22"), "Chapter 3 · Season 4");
        assert_eq!(season_label("23"), "Chapter 4 · Season 1");
        assert_eq!(season_label("28"), "Chapter 5 · Season 1");
        assert_ne!(season_label("19"), "Chapter 2 · Season 9");
        assert_ne!(season_label("20"), "Chapter 2 · Season 10");
    }

    #[test]
    fn og_and_remix_headings_join_their_numbered_season() {
        assert_eq!(season_label("C4 Season OG"), "Chapter 4 · Season OG");
        assert_eq!(season_label("27"), "Chapter 4 · Season OG");
        assert_eq!(season_label("Chapter 2 Remix"), "Chapter 2 · Remix");
        assert_eq!(season_label("32"), "Chapter 2 · Remix");
        assert_eq!(season_label("Chapter 2 · Season 12"), "Chapter 2 · Season 2");
        assert_eq!(season_label("Chapter 2 - Season 13"), "Chapter 2 · Season 3");
        assert_eq!(season_label("Chapter 5 · Season 28"), "Chapter 5 · Season 1");
    }

    /// Past the last settled boundary the number is kept, not turned into a chapter that
    /// might be wrong.
    #[test]
    fn later_seasons_keep_their_number_instead_of_a_guessed_chapter() {
        assert_eq!(season_label("37"), "Season 37");
        // And normalising the result again changes nothing, which `grouping` relies on.
        assert_eq!(season_label("Season 37"), "Season 37");
        assert_eq!(season_label(&season_label("14")), season_label("14"));
    }

    /// Every Roblox row from the archive carries the same `season` string, the archive's
    /// own name, so it cannot be what the rows are grouped by. The release year can.
    #[test]
    fn roblox_builds_group_by_the_year_they_were_released() {
        let a = row(Game::Roblox, "version-225e87fdb7254f64", "Roblox desktop · Windows player", "15/07/2025");
        let b = row(Game::Roblox, "version-4b6315bf1f0a4dbb", "Roblox desktop · Windows player", "21/5/2026");
        assert_eq!(a.grouping(), "2025");
        assert_eq!(b.grouping(), "2026");
    }

    #[test]
    fn an_explicit_era_tag_beats_the_release_date() {
        let tagged = row(Game::Roblox, "2016E", "", "15/07/2025");
        assert_eq!(tagged.grouping(), "2016 · Early");
    }

    /// A hash can contain four digits that read as a year. Searching a `version-…` name for
    /// an era would file that build under a year it has nothing to do with.
    #[test]
    fn a_hash_that_looks_like_a_year_is_not_an_era() {
        let unlucky = row(Game::Roblox, "version-ab2019cd12345678", "", "01/02/2025");
        assert_eq!(unlucky.grouping(), "2025");

        let undated = row(Game::Roblox, "version-ab2019cd12345678", "", "");
        assert_eq!(undated.grouping(), "Unknown era");
    }

    #[test]
    fn groups_are_listed_oldest_first_with_their_counts() {
        let rows = vec![
            row(Game::Fortnite, "a", "Online Testing", ""),
            row(Game::Fortnite, "b", "37", ""),
            row(Game::Fortnite, "c", "11", ""),
            row(Game::Fortnite, "d", "Chapter 1 · Season 4", ""),
            row(Game::Fortnite, "e", "4", ""),
            row(Game::Fortnite, "f", "Pre-Battle Royale", ""),
            row(Game::Fortnite, "g", "", ""),
            row(Game::Roblox, "version-x", "", "01/01/2025"),
        ];
        let groups = groupings(&rows, Game::Fortnite);
        let names: Vec<&str> = groups.iter().map(|(g, _)| g.as_str()).collect();
        assert_eq!(
            names,
            [
                "Pre-Battle Royale (Alpha / Save the World)",
                "Chapter 1 · Season 4",
                "Chapter 2 · Season 1",
                "Season 37",
                "Online Testing",
                "Unknown season",
            ]
        );
        // `4` and `Chapter 1 · Season 4` are one group now, with both builds in it.
        assert_eq!(groups[1].1, 2);
        // Another game's rows are not counted.
        assert!(groups.iter().all(|(g, _)| g != "2025"));
    }

    #[test]
    fn roblox_years_and_tags_sort_in_order() {
        let rows = vec![
            row(Game::Roblox, "2016L", "", ""),
            row(Game::Roblox, "version-a", "", "01/01/2026"),
            row(Game::Roblox, "2016E", "", ""),
            row(Game::Roblox, "version-b", "", "01/01/2025"),
            row(Game::Roblox, "version-c", "", ""),
        ];
        let names: Vec<String> =
            groupings(&rows, Game::Roblox).into_iter().map(|(g, _)| g).collect();
        assert_eq!(names, ["2016 · Early", "2016 · Late", "2025", "2026", "Unknown era"]);
    }

    #[test]
    fn each_game_is_grouped_by_its_own_idea_of_a_period() {
        assert_eq!(Game::Fortnite.grouping_label(), "SEASON");
        assert_eq!(Game::Roblox.grouping_label(), "ERA");
    }

    /// A Roblox row carries no season, so the era stands in; a Fortnite row keeps its
    /// season verbatim.
    #[test]
    fn a_row_is_grouped_by_season_or_era_as_the_game_requires() {
        let roblox = RemoteBuild {
            platform: BuildPlatform::Windows,
            game: Game::Roblox,
            name: "2014M".into(),
            season: String::new(),
            date: String::new(),
            engine: String::new(),
            mirrors: vec![],
            source: String::new(),
        };
        assert_eq!(roblox.grouping(), "2014 · Mid");

        let fortnite = RemoteBuild {
            platform: BuildPlatform::Windows,
            game: Game::Fortnite,
            name: "5.41-CL-4363240".into(),
            season: "Chapter 1 · Season 5".into(),
            date: String::new(),
            engine: String::new(),
            mirrors: vec![],
            source: String::new(),
        };
        assert_eq!(fortnite.grouping(), "Chapter 1 · Season 5");
    }

    #[test]
    fn parses_the_build_strings_the_archives_use() {
        let v = BuildVersion::parse("1.7.2-CL-3700114").unwrap();
        assert_eq!((v.major, v.minor, v.patch, v.cl), (1, 7, 2, Some(3700114)));

        // Padded minors, as the archive writes them.
        let v = BuildVersion::parse("12.00-CL-12905909").unwrap();
        assert_eq!((v.major, v.minor, v.cl), (12, 0, Some(12905909)));

        // Later seasons dropped the CL number.
        let v = BuildVersion::parse("19.10-CL-N/A").unwrap();
        assert_eq!((v.major, v.minor), (19, 10));
        assert_eq!(v.cl, None);

        // Pre-Battle Royale builds are prefixed.
        let v = BuildVersion::parse("OT6.5-CL-2870186").unwrap();
        assert_eq!((v.major, v.minor, v.cl), (6, 5, Some(2870186)));

        assert_eq!(BuildVersion::parse("N/A"), None);
    }

    #[test]
    fn versions_order_naturally() {
        let older = BuildVersion::parse("1.7.2-CL-3700114").unwrap();
        let newer = BuildVersion::parse("1.8.1-CL-3729133").unwrap();
        assert!(older < newer);

        // A higher patch in the same minor still sorts correctly.
        let a = BuildVersion::parse("4.4-CL-4117433").unwrap();
        let b = BuildVersion::parse("4.4.1-CL-4127312").unwrap();
        assert!(a < b);
    }

    #[test]
    fn normalises_every_season_heading_shape() {
        assert_eq!(season_label("Season 3"), "Chapter 1 · Season 3");
        assert_eq!(season_label("Season X/10"), "Chapter 1 · Season 10");
        assert_eq!(season_label("Season 11"), "Chapter 2 · Season 1");
        assert_eq!(season_label("Chapter 2 - Season 1"), "Chapter 2 · Season 1");
        assert_eq!(season_label("Season 0 & 1"), "Chapter 1 · Season 0 & 1");
        assert_eq!(
            season_label("Pre-BattleRoyale"),
            "Pre-Battle Royale (Alpha / Save the World)"
        );
        // Unknown headings pass through untouched.
        assert_eq!(season_label("Online Testing"), "Online Testing");
    }

    #[test]
    fn names_a_local_build_from_the_catalogue() {
        let catalogue = vec![
            build("1.7.2-CL-3700114", "Chapter 1 · Season 1"),
            build("1.10-CL-3790078", "Chapter 1 · Season 1"),
            build("2.1.0-CL-3825894", "Chapter 1 · Season 2"),
        ];
        // A build between two catalogue entries takes the newest one below it.
        let v = BuildVersion::parse("1.9-CL-3757339").unwrap();
        assert_eq!(season_for_version(&v, &catalogue), "Chapter 1 · Season 1");
        // Exact and newer versions map forward.
        let v = BuildVersion::parse("2.2.0-CL-3841827").unwrap();
        assert_eq!(season_for_version(&v, &catalogue), "Chapter 1 · Season 2");
    }

    /// Past the point where the mapping is settled, with no catalogue to say otherwise,
    /// the version itself is shown rather than a guess.
    #[test]
    fn falls_back_when_nothing_matches() {
        let v = BuildVersion::parse("40.00").unwrap();
        assert_eq!(season_for_version(&v, &[]), "Version 40.0");
    }

    /// The whole point of the built-in table: a build the user just installed reads as its
    /// season before anything has been downloaded, not as `Version 1.7`.
    #[test]
fn season_zero_is_named_without_a_downloaded_catalogue() {
        // Retrora's numbering, not Epic's: 1.7.2 is Season 0 because it is the first season with
        // Battle Royale in it. Epic called it Season 1, which is where "two builds, one season"
        // came from - 1.7.2 and 1.8.1 are different seasons here.
        for build in ["1.7.0", "1.7.2-CL-3700114"] {
            let v = BuildVersion::parse(build).unwrap();
            assert_eq!(
                season_for_version(&v, &[]),
                "Season 0",
                "{build} should be Season 0"
            );
        }
        // And what came before it: everything up to 1.7.0 is pre-Battle Royale, which used to be
        // folded in with Season 1 from 1.4 onwards.
        for build in ["1.3.9", "1.4.0", "1.5.0", "1.6.0"] {
            let v = BuildVersion::parse(build).unwrap();
            assert_eq!(
                season_for_version(&v, &[]),
                "Pre-Battle Royale (Alpha / Save the World)",
                "{build} should be pre-Battle Royale"
            );
        }
    }

    /// The version boundaries between seasons are what a table like this gets wrong, so
    /// each side of each one is checked.
    #[test]
fn every_season_boundary_lands_on_the_right_side() {
        // The exact answer for every build installed on this machine, one season each, plus a
        // version on each side of every boundary.
        let cases = [
            ("1.3.9", "Pre-Battle Royale (Alpha / Save the World)"),
            ("1.6.9", "Pre-Battle Royale (Alpha / Save the World)"),
            // Season 0 is 1.7.x only: the first Battle Royale season.
            ("1.7.0", "Season 0"),
            ("1.7.2", "Season 0"),
            ("1.7.9", "Season 0"),
            // Season 1 is 1.8 through 1.9.1. Reading 1.8.x as Season 2 because the number went up
            // is the mistake this table made twice, in opposite directions.
            ("1.8.0", "Season 1"),
            ("1.8.1", "Season 1"),
            ("1.9.1", "Season 1"),
            // Season 2 is 1.10, 1.11 and the 2.x line. 1.11 is its first build and the first
            // UE4.19 one.
            ("1.10.0", "Season 2"),
            ("1.11.0", "Season 2"),
            ("2.1.0", "Season 2"),
            ("2.5.0", "Season 2"),
            ("3.0.0", "Season 3"),
            ("3.6.0", "Season 3"),
            ("4.0.0", "Season 4"),
            ("4.5.0", "Season 4"),
            ("5.0.0", "Season 5"),
            ("5.21.0", "Season 5"),
        ];
        for (build, expected) in cases {
            let v = BuildVersion::parse(build).unwrap();
            assert_eq!(
                season_for_version(&v, &[]),
                expected,
                "{build} should be {expected}"
            );
        }
    }

    /// The table stops where the mapping stops being settled, and defers to the archive
    /// rather than inventing an answer.
    #[test]
    fn versions_past_the_table_defer_to_the_catalogue() {
        let v = BuildVersion::parse("40.00-CL-40000000").unwrap();
        assert_eq!(season_for_version(&v, &[]), "Version 40.0");

        let catalogue = vec![build("40.00-CL-40000000", "Chapter 2 · Season 8")];
        assert_eq!(season_for_version(&v, &catalogue), "Chapter 2 · Season 8");
    }

    /// The catalogue is the authority where both could answer.
    #[test]
    fn the_catalogue_wins_over_the_built_in_table() {
        let v = BuildVersion::parse("1.7.2-CL-3700114").unwrap();
        let catalogue = vec![build("1.7.2-CL-3700114", "Season One (special)")];
        assert_eq!(season_for_version(&v, &catalogue), "Season One (special)");
    }

    /// A gap in the table would silently fall through to the version line, so the ranges
    /// are checked for overlap and for being in order.
    #[test]
    fn the_season_ranges_are_contiguous_and_ordered() {
        let mut previous: Option<&BuildVersion> = None;
        for (from, to, label) in KNOWN_SEASONS {
            assert!(from < to, "{label}: the range is empty");
            if let Some(previous) = previous {
                assert_eq!(previous, from, "{label}: does not start where the last ended");
            }
            previous = Some(to);
        }
    }

    fn build(name: &str, season: &str) -> RemoteBuild {
        RemoteBuild {
            platform: BuildPlatform::Windows,
            game: Game::Fortnite,
            name: name.into(),
            season: season.into(),
            date: String::new(),
            engine: String::new(),
            mirrors: vec!["https://example.invalid/a.zip".into()],
            source: "test".into(),
        }
    }
}


#[cfg(test)]
mod display_tests {
    use super::*;

    fn v(major: u32, minor: u32, patch: u32, cl: Option<u64>) -> BuildVersion {
        BuildVersion { major, minor, patch, cl }
    }

    #[test]
    fn a_version_prints_as_a_dotted_number_and_nothing_else() {
        // This is the fix for L4. `host_patch.rs` was writing
        // `no crash fix is known for BuildVersion { major: 1, minor: 8, patch: 1, cl: Some(3729133) }`
        // into a note, and `main.rs:663` joins notes onto the status line - so a player read a Rust
        // struct literal. The struct only had `Debug`, and `{version:?}` was the path of least
        // resistance.
        assert_eq!(v(1, 8, 1, Some(3729133)).to_string(), "1.8.1");
        assert_eq!(v(0, 6, 5, Some(2870186)).to_string(), "0.6.5");
        assert_eq!(v(5, 21, 0, None).to_string(), "5.21.0");
    }

    #[test]
    fn the_cl_number_is_never_part_of_the_default_form() {
        // `CL-3729133` is a build number, not a version, and `BuildVersion::parse` has already been
        // bitten by that once - it read a bare `CL-3729133` as major version 3729133. Putting the
        // number in a status line invites the same reading.
        let shown = v(1, 8, 1, Some(3729133)).to_string();
        assert!(!shown.contains("3729133"), "the CL number leaked into the default form: {shown}");
        assert!(!shown.contains("CL"), "{shown}");
        // And it is available deliberately, for a message that is *about* the build number.
        assert_eq!(v(1, 8, 1, Some(3729133)).with_cl(), "1.8.1 (CL-3729133)");
        assert_eq!(v(3, 6, 0, None).with_cl(), "3.6.0");
    }

    #[test]
    fn no_display_form_ever_looks_like_a_debug_form() {
        // The property that actually matters, and the one a "no status text contains `BuildVersion {`"
        // check can only approximate: whatever Display produces, it must not look like a struct.
        for version in [v(0, 0, 0, None), v(1, 7, 2, None), v(1, 8, 1, Some(3729133)), v(12, 0, 0, Some(1))] {
            let shown = version.to_string();
            assert!(!shown.contains('{'), "looks like a debug struct: {shown}");
            assert!(!shown.contains('}'), "looks like a debug struct: {shown}");
            assert!(!shown.contains("BuildVersion"), "{shown}");
            assert!(shown.split('.').count() == 3, "not a dotted version: {shown}");
        }
    }
}
