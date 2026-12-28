//! Reads the names of all settings from Codex itself. No command lists them, but the program holds most of
//! them as one text without separators, the others somewhere else, and how many there are.
//! `--strict-config` tells whether a word is one of them. Codex also takes some features at the top, which is
//! one more way to set them, so those are names there too.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::{Command, Stdio},
    thread,
};

/// Follows the names in the program, more than once, and each time some names can be missing.
const AFTER: &[u8] = b"struct ConfigToml with ";
const LONGEST: usize = 64;
const AT_ONCE: usize = 16;
/// No setting. It keeps Codex from starting a run when every other name is known.
const NO_NAME: &str = "uaa_check_no_setting";

/// `known` only saves time. `home` is an empty folder.
pub fn read(
    program: &Path,
    home: &Path,
    known: &BTreeSet<&str>,
) -> Result<BTreeSet<String>, String> {
    let codex = Codex { program, home };
    let listed = codex.ask(&["features", "list"])?;
    let words = listed
        .lines()
        .filter_map(|line| line.split_whitespace().next());
    let features: BTreeSet<&str> = words.collect();
    if features.is_empty() {
        return Err("`codex features list` printed nothing".into());
    }
    let mut names = codex.top_names(known)?;
    let at_the_top = codex.those(&features, Is::Feature)?;
    names.extend(at_the_top.into_iter().map(str::to_string));
    names.extend(features.iter().map(|name| format!("features.{name}")));
    Ok(names)
}

/// What Codex takes a name at the top for.
#[derive(Clone, Copy, PartialEq)]
enum Is {
    Setting,
    Feature,
    Nothing,
}

struct Codex<'a> {
    program: &'a Path,
    home: &'a Path,
}

impl Codex<'_> {
    fn ask(&self, arguments: &[&str]) -> Result<String, String> {
        let output = Command::new(self.program)
            .args(arguments)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.home)
            .env("CODEX_HOME", self.home)
            .current_dir(self.home)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| error.to_string())?;
        let text = [output.stdout, output.stderr].concat();
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    fn takes(&self, name: &str) -> Result<Is, String> {
        let [setting, none] = [name, NO_NAME].map(|name| format!("{name}=1"));
        let said = self.ask(&["--strict-config", "-c", &setting, "-c", &none, "exec", "-"])?;
        // It names the first thing it does not accept: this name, its value, or the one that is none.
        // The value of a feature is wrong "in `features`", also when the name is at the top.
        if name != "features" && said.contains("in `features`") {
            Ok(Is::Feature)
        } else if said.contains(&format!("unknown configuration field `{name}`")) {
            Ok(Is::Nothing)
        } else if said.contains("Error loading config.toml") {
            Ok(Is::Setting)
        } else {
            Err(format!("Codex did not say whether `{name}` is a setting"))
        }
    }

    /// Those of `names` that Codex takes for this.
    fn those<'n>(&self, names: &BTreeSet<&'n str>, what: Is) -> Result<Vec<&'n str>, String> {
        let names: Vec<_> = names.iter().copied().collect();
        let answers = thread::scope(|scope| {
            let part = names.len().div_ceil(AT_ONCE).max(1);
            let asked = names.chunks(part).map(|names| {
                scope.spawn(move || {
                    let answers = names.iter().map(|name| Ok((*name, self.takes(name)?)));
                    answers.collect::<Result<Vec<_>, String>>()
                })
            });
            let asked: Vec<_> = asked.collect();
            let ended = asked.into_iter().map(|part| part.join());
            let ended =
                ended.map(|part| part.unwrap_or_else(|_| Err("asking Codex failed".into())));
            ended.collect::<Result<Vec<_>, _>>()
        })?;
        let taken = answers.into_iter().flatten().filter(|(_, is)| *is == what);
        Ok(taken.map(|(name, _)| name).collect())
    }

    fn top_names(&self, known: &BTreeSet<&str>) -> Result<BTreeSet<String>, String> {
        let program = fs::read(self.program).map_err(|error| error.to_string())?;
        let (total, texts) = texts(&program)?;
        let mut asked: BTreeSet<&str> = known.iter().copied().collect();
        asked.retain(|name| !name.contains('.'));
        let mut names: BTreeSet<&str> = self.those(&asked, Is::Setting)?.into_iter().collect();
        let mut before = usize::MAX;
        // Every name found can part others from each other.
        while names.len() < total && names.len() != before {
            before = names.len();
            for text in &texts {
                let mut possible = between(text, &names);
                possible.retain(|name| asked.insert(name));
                names.extend(self.those(&possible, Is::Setting)?);
                if names.len() == total {
                    break;
                }
            }
        }
        if names.len() < total {
            let mut words = words(&program);
            words.retain(|word| asked.insert(word));
            // Most names have a `_`, and there are fewer such words.
            let (likely, others): (Vec<_>, Vec<_>) =
                words.into_iter().partition(|word| word.contains('_'));
            for part in likely.chunks(1000).chain(others.chunks(1000)) {
                names.extend(self.those(&part.iter().copied().collect(), Is::Setting)?);
                if names.len() == total {
                    break;
                }
            }
        }
        if names.len() == total {
            return Ok(names.into_iter().map(str::to_string).collect());
        }
        let new = names.iter().filter(|name| !known.contains(*name));
        let new: Vec<_> = new.copied().collect();
        Err(format!(
            "Codex has {total} settings, and {} of them could be read. New ones among those: {}",
            names.len(),
            new.join(", ")
        ))
    }
}

/// Every word of its own in the program that can be a name.
fn words(program: &[u8]) -> BTreeSet<&str> {
    let part = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    program
        .split(|byte| !part(byte))
        .filter(|word| (3..=LONGEST).contains(&word.len()) && word[0].is_ascii_lowercase())
        .filter(|word| !word.iter().any(u8::is_ascii_uppercase))
        .filter_map(|word| std::str::from_utf8(word).ok())
        .collect()
}

/// What can be a name and is not known: all that starts or ends next to a known one.
fn between<'t>(text: &'t str, names: &BTreeSet<&str>) -> BTreeSet<&'t str> {
    let mut longest: Vec<_> = names.iter().collect();
    longest.sort_by_key(|name| std::cmp::Reverse(name.len()));
    let mut taken = vec![false; text.len()];
    let mut edges = BTreeSet::from([text.len()]);
    for name in longest {
        for (start, _) in text.match_indices(*name) {
            let place = start..start + name.len();
            if !taken[place.clone()].contains(&true) {
                taken[place.clone()].fill(true);
                edges.extend([place.start, place.end]);
            }
        }
    }
    let mut possible = BTreeSet::new();
    let gaps = edges.iter().zip(edges.iter().skip(1));
    for (start, end) in gaps.filter(|(start, _)| !taken[**start]) {
        // A new name can hold a known one, so the names next to the gap count too.
        let first = edges.range(..start).next_back().unwrap_or(start);
        let last = edges.range(end + 1..).next().unwrap_or(end);
        for length in 2..=LONGEST {
            possible.extend(
                [first, start]
                    .into_iter()
                    .filter_map(|at| text.get(*at..at + length)),
            );
            let ending = [end, last].into_iter();
            possible.extend(ending.filter_map(|at| text.get(at.checked_sub(length)?..*at)));
        }
    }
    possible
}

/// How many settings there are, and every text with their names, the longest first.
fn texts(program: &[u8]) -> Result<(usize, Vec<&str>), String> {
    let mut found: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    let mut from = 0;
    while let Some(at) = position(&program[from..], AFTER) {
        let at = from + at;
        from = at + AFTER.len();
        let count = program[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit());
        let count = std::str::from_utf8(&program[from..from + count.count()]);
        let name = |byte: &&u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_');
        let length = program[..at].iter().rev().take_while(name).count();
        let text = std::str::from_utf8(&program[at - length..at]);
        if let (Ok(Ok(count)), Ok(text)) = (count.map(str::parse), text) {
            found.entry(count).or_default().push(text);
        }
    }
    let mut found = found.into_iter();
    let (Some((total, mut texts)), None) = (found.next(), found.next()) else {
        return Err("the program does not hold the names of its settings as 0.156.1 does".into());
    };
    texts.sort_by_key(|text| std::cmp::Reverse(text.len()));
    Ok((total, texts))
}

fn position(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    let mut from = 0;
    loop {
        let first = bytes[from..].iter().position(|byte| *byte == wanted[0])?;
        if bytes[from + first..].starts_with(wanted) {
            return Some(from + first);
        }
        from += first + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_read_from_before_each_mark() {
        let program =
            b"\0struct Other with 2 elements\0modelcloudstruct ConfigToml with 3 elements\
            \x01hooksmodelcloudstruct ConfigToml with 3 elementsstruct ";
        let (total, found) = texts(program).unwrap();
        assert_eq!((total, found), (3, vec!["hooksmodelcloud", "modelcloud"]));
        assert!(texts(b"struct Other with 2 elements").is_err());
    }

    #[test]
    fn a_new_name_is_among_what_lies_between_the_known_ones() {
        let known = BTreeSet::from(["model", "hooks", "tools"]);
        for (text, new) in [
            ("modelcloudhooks", "cloud"),
            ("hooksreview_modeltools", "review_model"),
            ("hooksmodel_sizetools", "model_size"),
            ("hookstoolscloud", "cloud"),
            ("junktools_otherhooks", "tools_other"),
        ] {
            assert!(between(text, &known).contains(new), "{new} in {text}");
        }
    }
}
