//! The text of `EditorTweaks.ini`: `Key=Value` lines, one per setting.
//!
//! Every save rewrites the whole file, so what this version can't show is remembered when the file
//! is read ([`Kept`]) and written back:
//!
//! - settings it doesn't have (a newer version's);
//! - values it can't show as they are (an option or a range a newer version added), until the
//!   player changes that setting here.
//!
//! No settings here: the caller says what each line means to it ([`Taken`]).

/// The comment before the lines of settings this version doesn't have.
const OTHERS_COMMENT: &str = "; Settings of other versions of the mod, kept for them:\n";

/// What a setting made of the value read for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    /// Whether the value was one the setting can have (if not, it keeps the value it had).
    pub understood: bool,
    /// The setting's value now, as it would be written.
    pub now: String,
}

/// What a file holds for other versions of the mod, to write back with this one's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// Keys no setting has, and their values, in the file's order.
    others: Vec<(String, String)>,
    /// Values written otherwise than this version would.
    values: Vec<Value>,
}

impl Kept {
    /// Nothing kept.
    pub const fn new() -> Self {
        Self {
            others: Vec::new(),
            values: Vec::new(),
        }
    }
}

/// A value of one of our settings that this version would write differently.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Value {
    key: String,
    /// As the file has it.
    text: String,
    /// What the setting became when it was read: while it stays so, the player didn't change it.
    read_as: String,
}

/// A read file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub kept: Kept,
    /// Keys no setting has (kept), to log.
    pub unknown: Vec<String>,
    /// Lines that mean nothing here, to log: without a `=` (dropped), or with a value their
    /// setting can't have (kept).
    pub unread: Vec<String>,
}

/// Reads a file's text. `take` gives a setting its value, by key (in any case); `None` if no setting
/// has that key. The last line of a key wins.
pub fn read(text: &str, mut take: impl FnMut(&str, &str) -> Option<Taken>) -> Read {
    let mut read = Read::default();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with([';', '#', '[']) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            read.unread.push(line.to_owned());
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let Some(taken) = take(key, value) else {
            match find(&mut read.kept.others, key) {
                Some(known) => value.clone_into(known),
                None => {
                    read.kept.others.push((key.to_owned(), value.to_owned()));
                    read.unknown.push(key.to_owned());
                }
            }
            continue;
        };
        if !taken.understood {
            read.unread.push(line.to_owned());
        }
        read.kept
            .values
            .retain(|known| !known.key.eq_ignore_ascii_case(key));
        if taken.now != value {
            read.kept.values.push(Value {
                key: key.to_owned(),
                text: value.to_owned(),
                read_as: taken.now,
            });
        }
    }
    read
}

/// The value of `key` (in any case) in `lines`.
fn find<'a>(lines: &'a mut [(String, String)], key: &str) -> Option<&'a mut String> {
    lines
        .iter_mut()
        .find(|(known, _)| known.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

/// The file's text: `header`, then `settings` (each one's key and value as this version writes it),
/// then what was `kept` for other versions. A kept value whose setting changed since it was read
/// is forgotten: the player chose another one here.
pub fn write<'a>(
    header: &str,
    settings: impl IntoIterator<Item = (&'a str, String)>,
    kept: &mut Kept,
) -> String {
    let mut text = header.to_owned();
    for (key, saved) in settings {
        let known = kept
            .values
            .iter()
            .position(|value| value.key.eq_ignore_ascii_case(key));
        let value = match known {
            Some(index) if kept.values[index].read_as == saved => kept.values[index].text.clone(),
            Some(index) => {
                kept.values.remove(index);
                saved
            }
            None => saved,
        };
        text += &format!("{key}={value}\n");
    }
    if !kept.others.is_empty() {
        text += OTHERS_COMMENT;
        for (key, value) in &kept.others {
            text += &format!("{key}={value}\n");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "; comment\n[EditorTweaks]\n";

    /// A version of the mod with one choice and one number.
    struct Mod {
        options: &'static [&'static str],
        panel: String,
        max: u32,
        speed: u32,
        kept: Kept,
    }

    impl Mod {
        fn new(options: &'static [&'static str], max: u32) -> Self {
            Self {
                options,
                panel: options[0].to_owned(),
                max,
                speed: 10,
                kept: Kept::default(),
            }
        }

        fn load(&mut self, text: &str) -> Read {
            let read = read(text, |key, value| match key.to_ascii_lowercase().as_str() {
                "panel" => {
                    let option = self
                        .options
                        .iter()
                        .find(|option| option.eq_ignore_ascii_case(value));
                    if let Some(option) = option {
                        self.panel = (*option).to_owned();
                    }
                    Some(Taken {
                        understood: option.is_some(),
                        now: self.panel.clone(),
                    })
                }
                "speed" => {
                    let number = value.parse::<u32>().ok();
                    if let Some(number) = number {
                        self.speed = number.min(self.max);
                    }
                    Some(Taken {
                        understood: number.is_some(),
                        now: self.speed.to_string(),
                    })
                }
                _ => None,
            });
            self.kept = read.kept.clone();
            read
        }

        fn save(&mut self) -> String {
            let settings = [
                ("Panel", self.panel.clone()),
                ("Speed", self.speed.to_string()),
            ];
            write(HEADER, settings, &mut self.kept)
        }
    }

    fn older() -> Mod {
        Mod::new(&["Off", "Semi"], 100)
    }

    #[test]
    fn a_file_of_this_version_is_written_as_before() {
        let text = format!("{HEADER}Panel=Semi\nSpeed=42\n");
        let mut older = older();
        let read = older.load(&text);
        assert_eq!(read, Read::default());
        assert_eq!(older.save(), text);
    }

    #[test]
    fn no_file_writes_only_the_settings() {
        assert_eq!(older().save(), format!("{HEADER}Panel=Off\nSpeed=10\n"));
    }

    #[test]
    fn settings_of_a_newer_version_survive_any_number_of_saves() {
        let mut older = older();
        let read = older.load("[EditorTweaks]\nEditorMode=FastEdit\nSpeed=42\nNodeGrid=True\n");
        assert_eq!(read.unknown, ["EditorMode", "NodeGrid"]);
        assert!(read.unread.is_empty());
        older.speed = 50;
        let first = older.save();
        assert_eq!(
            first,
            format!(
                "{HEADER}Panel=Off\nSpeed=50\n{OTHERS_COMMENT}EditorMode=FastEdit\nNodeGrid=True\n"
            )
        );
        // Read again by the same version: nothing added, nothing lost.
        let mut again = super::tests::older();
        again.load(&first);
        assert_eq!(again.save(), first);
    }

    #[test]
    fn a_newer_option_is_kept_until_the_setting_changes() {
        let mut older = older();
        let read = older.load("Panel=Full\n");
        assert_eq!(read.unread, ["Panel=Full"]);
        // It shows as the default here, but the file keeps the choice.
        assert_eq!(older.panel, "Off");
        assert!(older.save().contains("Panel=Full\n"));
        // Another setting changing doesn't matter.
        older.speed = 20;
        assert!(older.save().contains("Panel=Full\n"));
        // Chosen here: that's what the player wants now, also once back on the default.
        older.panel = "Semi".to_owned();
        assert!(older.save().contains("Panel=Semi\n"));
        older.panel = "Off".to_owned();
        assert!(older.save().contains("Panel=Off\n"));
    }

    #[test]
    fn a_number_out_of_this_versions_range_is_kept_too() {
        let mut older = older();
        let read = older.load("Speed=500\n");
        assert!(read.unread.is_empty());
        assert_eq!(older.speed, 100);
        assert!(older.save().contains("Speed=500\n"));
        older.speed = 99;
        assert!(older.save().contains("Speed=99\n"));
    }

    #[test]
    fn the_last_line_of_a_key_wins_whatever_its_case() {
        let mut older = older();
        older.load("Panel=Full\npanel=semi\nMode=A\nMODE=B\n");
        let text = older.save();
        assert!(text.contains("Panel=semi\n"), "{text}");
        assert!(text.contains("Mode=B\n"), "{text}");
        assert_eq!(text.to_ascii_lowercase().matches("mode=").count(), 1);
        assert_eq!(text.to_ascii_lowercase().matches("panel=").count(), 1);
    }

    #[test]
    fn comments_and_lines_without_a_value_are_not_kept() {
        let mut older = older();
        let read = older.load("; hello\n# hi\n[Other]\n\nnonsense\nEmpty=\nA=b=c\n");
        assert_eq!(read.unread, ["nonsense"]);
        let text = older.save();
        assert!(!text.contains("nonsense") && !text.contains("hello"));
        assert!(text.ends_with("Empty=\nA=b=c\n"), "{text}");
    }
}
