//! Decides whether to remind the player that a newer Editor Tweaks release is out.
//!
//! The mod asks GitHub's API (`GET /repos/<owner>/<repo>/releases/latest`) and hands the JSON
//! response body to this crate as a string. Release tags are named `vX.Y.Z`. There is no network
//! code and no JSON library here: just version parsing, a small scan for the tag name, and the
//! reminder rule.
//!
//! Two major versions may be kept up side by side (0.2 for those who stay on it, and 1.0). Only
//! once the latest release is of another major than the player's ([`other_major`]) does the mod
//! ask for the list of releases too, and an update of the player's own major goes first.

use core::fmt;

/// The longest tag name, in bytes, that [`tag_name`] accepts.
const MAX_TAG_LEN: usize = 64;

/// The JSON key of a release's tag.
const TAG_KEY: &str = "\"tag_name\"";

/// A release's version, `major.minor.patch`.
///
/// The field order matters: the derived ordering compares `major` first, then `minor`, then
/// `patch`, which is exactly how versions are ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// The first number; changes for big releases.
    pub major: u32,
    /// The second number.
    pub minor: u32,
    /// The third number; changes for small fixes.
    pub patch: u32,
}

impl Version {
    /// Parses `X.Y.Z` (as Cargo's `CARGO_PKG_VERSION`) or a tag `vX.Y.Z` (also `V`).
    ///
    /// There must be exactly three parts of ASCII digits only (no sign, no spaces, no empty part,
    /// each fits in a `u32`). Anything else, such as a pre-release or build suffix (`-beta`, `+1`)
    /// or two or four parts, gives `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix(['v', 'V']).unwrap_or(text);
        let mut parts = digits.split('.');
        let major = parse_part(parts.next()?)?;
        let minor = parse_part(parts.next()?)?;
        let patch = parse_part(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

/// One number of a version: ASCII digits only, at least one, and it fits in a `u32`.
fn parse_part(part: &str) -> Option<u32> {
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

impl fmt::Display for Version {
    /// Writes the version as a tag, `vX.Y.Z`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The `tag_name` of a GitHub release JSON object (`releases/latest`'s body): the string value of
/// the first `"tag_name"` key.
///
/// This is a minimal scan, not a JSON parser: it finds `"tag_name"`, skips whitespace, expects
/// `:`, skips whitespace, expects `"`, and returns the text up to the next `"`. It gives `None` if
/// any step fails, if the value contains a backslash (tags never need escapes), or if the value is
/// longer than 64 bytes.
pub fn tag_name(json: &str) -> Option<&str> {
    let after_key = &json[json.find(TAG_KEY)? + TAG_KEY.len()..];
    let after_colon = after_key.trim_start().strip_prefix(':')?;
    let value_and_rest = after_colon.trim_start().strip_prefix('"')?;
    let value = &value_and_rest[..value_and_rest.find('"')?];
    if value.contains('\\') || value.len() > MAX_TAG_LEN {
        return None;
    }
    Some(value)
}

/// Whether `latest` is of another major version than `current`, so that a release of `current`'s
/// own may be hidden behind it.
pub fn other_major(current: Version, latest: Version) -> bool {
    latest.major != current.major
}

/// The newest release of `major` in the list of releases' JSON (`/releases`'s body), pre-releases
/// and tags that aren't versions left out.
///
/// As in [`tag_name`], a scan: each release is what follows its `"tag_name"` until the next one's.
/// (Quotes in the releases' own texts are escaped, so they can't look like a key.)
pub fn newest_of_major(json: &str, major: u32) -> Option<Version> {
    json.match_indices(TAG_KEY)
        .map(|(start, _)| {
            let rest = &json[start..];
            let end = rest[TAG_KEY.len()..]
                .find(TAG_KEY)
                .map_or(rest.len(), |next| TAG_KEY.len() + next);
            &rest[..end]
        })
        .filter(|release| is_final(release))
        .filter_map(|release| Version::parse(tag_name(release)?))
        .filter(|version| version.major == major)
        .max()
}

/// Whether a release's JSON says it isn't a pre-release.
fn is_final(release: &str) -> bool {
    const KEY: &str = "\"prerelease\"";
    release
        .find(KEY)
        .and_then(|key| {
            release[key + KEY.len()..]
                .trim_start()
                .strip_prefix(':')?
                .trim_start()
                .strip_prefix("false")
        })
        .is_some()
}

/// The releases the player asked not to be reminded of again: the newest one of each major version,
/// so skipping 1.0 doesn't hide an update of 0.2, nor the other way round.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Skipped(Vec<Version>);

impl Skipped {
    /// Reads what its `Display` wrote: versions between commas (one alone is what the mod wrote
    /// up to 0.1.1). What isn't a version is left out.
    pub fn parse(text: &str) -> Self {
        let mut skipped = Self::default();
        for version in text.split(',').map(str::trim).filter_map(Version::parse) {
            skipped.add(version);
        }
        skipped
    }

    /// Skips `version` and the older ones of its major.
    pub fn add(&mut self, version: Version) {
        match self
            .0
            .iter_mut()
            .find(|known| !other_major(**known, version))
        {
            Some(known) => *known = version.max(*known),
            None => {
                self.0.push(version);
                self.0.sort();
            }
        }
    }

    /// Whether the player asked not to be reminded of `version`.
    pub fn contains(&self, version: Version) -> bool {
        self.0
            .iter()
            .any(|known| !other_major(*known, version) && version <= *known)
    }
}

impl fmt::Display for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, version) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{version}")?;
        }
        Ok(())
    }
}

/// The newer release to remind about, if any: the first of `releases` that is newer than `current`
/// and not `skipped`. `releases` are the newest of the player's own major, if it was asked for,
/// then the latest.
pub fn to_remind(
    current: Version,
    releases: impl IntoIterator<Item = Version>,
    skipped: &Skipped,
) -> Option<Version> {
    releases
        .into_iter()
        .find(|&release| release > current && !skipped.contains(release))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u32, minor: u32, patch: u32) -> Version {
        Version {
            major,
            minor,
            patch,
        }
    }

    #[test]
    fn parses_plain_and_tagged_versions() {
        assert_eq!(Version::parse("0.1.0"), Some(v(0, 1, 0)));
        assert_eq!(Version::parse("v1.2.3"), Some(v(1, 2, 3)));
        assert_eq!(Version::parse("V10.20.30"), Some(v(10, 20, 30)));
        assert_eq!(
            Version::parse("4294967295.4294967295.4294967295"),
            Some(v(u32::MAX, u32::MAX, u32::MAX))
        );
    }

    #[test]
    fn rejects_malformed_versions() {
        for bad in [
            "",
            "v",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "v1.2.3+1",
            "1..3",
            " 1.2.3",
            "1.2.3 ",
            "+1.2.3",
            "-1.2.3",
            "vv1.2.3",
            "1.2.x",
            "4294967296.0.0",
            "1.2.",
            ".1.2",
            "1.2.3.",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?} should not parse");
        }
    }

    #[test]
    fn orders_by_major_then_minor_then_patch() {
        assert!(v(1, 10, 0) > v(1, 9, 0));
        assert!(v(0, 2, 0) > v(0, 1, 9));
        assert!(v(2, 0, 0) > v(1, 99, 99));
        assert!(v(1, 2, 4) > v(1, 2, 3));
        assert_eq!(v(1, 2, 3), v(1, 2, 3));
    }

    #[test]
    fn parsed_versions_order_numerically_not_as_text() {
        let nine = Version::parse("1.9.0").unwrap();
        let ten = Version::parse("1.10.0").unwrap();
        assert!(ten > nine);
    }

    #[test]
    fn displays_as_a_tag() {
        assert_eq!(v(1, 2, 3).to_string(), "v1.2.3");
        assert_eq!(v(0, 1, 0).to_string(), "v0.1.0");
        let parsed = Version::parse("V10.20.30").unwrap();
        assert_eq!(Version::parse(&parsed.to_string()), Some(parsed));
    }

    const GITHUB_BODY: &str = r#"{
  "url": "https://api.github.com/repos/someone/editortweaks/releases/123456",
  "html_url": "https://github.com/someone/editortweaks/releases/tag/v1.2.3",
  "id": 123,
  "tag_name": "v1.2.3",
  "name": "Editor Tweaks 1.2.3",
  "draft": false,
  "body": "Fixes things.\r\n\"tag_name\": \"v9.9.9\""
}"#;

    #[test]
    fn finds_tag_in_a_pretty_printed_github_body() {
        assert_eq!(tag_name(GITHUB_BODY), Some("v1.2.3"));
    }

    #[test]
    fn finds_tag_in_compact_json() {
        assert_eq!(tag_name(r#"{"tag_name":"v1.0.0"}"#), Some("v1.0.0"));
    }

    #[test]
    fn finds_tag_with_whitespace_around_the_colon() {
        assert_eq!(tag_name("{\"tag_name\"  \n:\t \"v2.0.0\"}"), Some("v2.0.0"));
    }

    #[test]
    fn takes_the_first_tag_name_key() {
        let json = r#"{"tag_name": "v1.0.0", "tag_name": "v2.0.0"}"#;
        assert_eq!(tag_name(json), Some("v1.0.0"));
    }

    #[test]
    fn tag_name_fails_without_a_string_value() {
        assert_eq!(tag_name(r#"{"name": "x"}"#), None);
        assert_eq!(tag_name(""), None);
        assert_eq!(tag_name(r#"{"tag_name": null}"#), None);
        assert_eq!(tag_name(r#"{"tag_name": 5}"#), None);
        assert_eq!(tag_name(r#"{"tag_name""#), None);
        assert_eq!(tag_name(r#"{"tag_name" "v1.0.0"}"#), None);
    }

    #[test]
    fn tag_name_fails_on_an_unterminated_string() {
        assert_eq!(tag_name(r#"{"tag_name": "v1.0.0"#), None);
    }

    #[test]
    fn tag_name_fails_on_an_escaped_value() {
        assert_eq!(tag_name(r#"{"tag_name": "v1\"x"}"#), None);
    }

    #[test]
    fn tag_name_length_limit_is_64_bytes() {
        let ok = "v".repeat(64);
        let long = "v".repeat(65);
        assert_eq!(
            tag_name(&format!("{{\"tag_name\": \"{ok}\"}}")),
            Some(ok.as_str())
        );
        assert_eq!(tag_name(&format!("{{\"tag_name\": \"{long}\"}}")), None);
    }

    #[test]
    fn tag_name_handles_multibyte_text() {
        assert_eq!(tag_name("{\"é\": 1, \"tag_name\": \"vé\"}"), Some("vé"));
    }

    /// The reminder when only the latest release was asked for.
    fn remind(current: Version, latest: Version, skipped: &str) -> Option<Version> {
        assert!(!other_major(current, latest));
        to_remind(current, [latest], &Skipped::parse(skipped))
    }

    #[test]
    fn reminds_about_a_newer_release() {
        assert_eq!(remind(v(1, 0, 0), v(1, 1, 0), ""), Some(v(1, 1, 0)));
        assert_eq!(remind(v(0, 2, 0), v(0, 2, 1), ""), Some(v(0, 2, 1)));
    }

    #[test]
    fn does_not_remind_about_the_same_or_an_older_release() {
        assert_eq!(remind(v(1, 1, 0), v(1, 1, 0), ""), None);
        assert_eq!(remind(v(1, 1, 0), v(1, 0, 9), ""), None);
    }

    #[test]
    fn respects_the_skipped_release() {
        let current = v(0, 2, 0);
        let latest = v(0, 2, 2);
        // Skipped exactly this release.
        assert_eq!(remind(current, latest, "v0.2.2"), None);
        // Skipped an older release: the newer one is worth a reminder.
        assert_eq!(remind(current, latest, "v0.2.1"), Some(latest));
        // Skipped a release newer than the latest (e.g. it was withdrawn).
        assert_eq!(remind(current, latest, "v0.2.3"), None);
        // Not a version.
        assert_eq!(remind(current, latest, "nonsense"), Some(latest));
    }

    #[test]
    fn an_update_of_the_players_major_goes_first() {
        let current = v(0, 2, 0);
        let releases = [v(0, 2, 3), v(1, 0, 0)];
        let remind = |skipped: &str| to_remind(current, releases, &Skipped::parse(skipped));
        assert_eq!(remind(""), Some(v(0, 2, 3)));
        // Skipped, the other major's is next, then nothing.
        assert_eq!(remind("v0.2.3"), Some(v(1, 0, 0)));
        assert_eq!(remind("v0.2.3, v1.0.0"), None);
        // Skipping 1.0 says nothing about 0.2's updates.
        assert_eq!(remind("v1.0.0"), Some(v(0, 2, 3)));
        assert_eq!(remind("v0.2.2, v1.0.0"), Some(v(0, 2, 3)));
        // Up to date with its own major.
        let up_to_date = |skipped: &str| to_remind(v(0, 2, 3), releases, &Skipped::parse(skipped));
        assert_eq!(up_to_date(""), Some(v(1, 0, 0)));
        assert_eq!(up_to_date("v1.0.0"), None);
        // On 1.0, with an older major's update marked as the latest release.
        let newest = to_remind(v(1, 0, 0), [v(1, 0, 1), v(0, 2, 4)], &Skipped::default());
        assert_eq!(newest, Some(v(1, 0, 1)));
        let newest = to_remind(v(1, 0, 1), [v(1, 0, 1), v(0, 2, 4)], &Skipped::default());
        assert_eq!(newest, None);
    }

    #[test]
    fn skipped_releases_are_kept_per_major() {
        let mut skipped = Skipped::parse("");
        assert_eq!(skipped.to_string(), "");
        // One alone is written as before.
        skipped.add(v(0, 2, 1));
        assert_eq!(skipped.to_string(), "v0.2.1");
        skipped.add(v(1, 0, 0));
        skipped.add(v(0, 2, 3));
        skipped.add(v(0, 2, 2));
        assert_eq!(skipped.to_string(), "v0.2.3, v1.0.0");
        assert_eq!(Skipped::parse(&skipped.to_string()), skipped);
        assert!(skipped.contains(v(0, 1, 9)) && !skipped.contains(v(0, 2, 4)));
        assert!(skipped.contains(v(1, 0, 0)) && !skipped.contains(v(2, 0, 0)));
    }

    const LIST: &str = r#"[
  {"tag_name": "v1.1.0", "draft": false, "prerelease": false, "body": "x"},
  {"tag_name": "v0.2.9", "draft": false, "prerelease": true, "body": "a test"},
  {"tag_name": "v0.2.3", "draft": false, "prerelease": false,
   "body": "Says \"tag_name\": \"v0.9.9\", \"prerelease\": true"},
  {"tag_name": "nightly", "draft": false, "prerelease": false, "body": null},
  {"tag_name": "v0.2.10", "draft": false, "prerelease" : false, "body": ""},
  {"tag_name": "v0.1.1", "draft": false, "prerelease": false, "body": ""}
]"#;

    #[test]
    fn finds_the_newest_release_of_a_major() {
        assert_eq!(newest_of_major(LIST, 0), Some(v(0, 2, 10)));
        assert_eq!(newest_of_major(LIST, 1), Some(v(1, 1, 0)));
        assert_eq!(newest_of_major(LIST, 2), None);
        assert_eq!(newest_of_major("[]", 0), None);
        assert_eq!(newest_of_major("", 0), None);
        // Cut short: not known to be a final release.
        assert_eq!(newest_of_major(r#"[{"tag_name": "v0.2.1""#, 0), None);
    }
}
