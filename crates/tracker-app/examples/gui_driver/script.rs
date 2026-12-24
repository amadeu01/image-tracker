//! The script language: one command per line, `#` starts a comment line.

use std::fmt;

use eframe::egui;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Let this many seconds pass.
    Wait(f32),
    /// Wait until some painted text contains this.
    WaitFor(String),
    /// Wait until no painted text contains this.
    WaitGone(String),
    /// Wait until the picture shows the current frame.
    WaitPicture,
    /// Wait until text containing this is painted on the video picture.
    OnPicture(String),
    /// Wait until the value card under this label reads exactly this.
    Stat(String, String),
    /// For this many seconds, neither the frame nor the tracked frame count
    /// may change.
    Still(f32),
    /// Wait until neither the frame nor the tracked frame count has changed
    /// for this many seconds; the step's time limit ends the wait.
    Settle(f32),
    /// Wait until the frame has changed this many times, never leaving
    /// `first..=last`.
    Advances(u32, u64, u64),
    /// Click the widget showing this text (the topmost, exact match first).
    Click(String),
    /// Click the picture at these video pixel coordinates, once it shows
    /// the current frame.
    Video(f32, f32),
    /// Remember where on the window these video pixel coordinates are now.
    Aim(f32, f32),
    /// Click where `aim` pointed, wherever the picture is by now.
    Fire,
    /// Type a frame number into the scrub bar's frame box.
    Frame(u64),
    /// Press and release a key, by egui's name for it (`Space`, `S`).
    Key(egui::Key),
    /// Save a screenshot under this name.
    Shot(String),
    /// Wait until a file beside the video has this in its name.
    WaitFile(String),
    /// Open the file of this name beside the video, as the dialog would.
    Open(String),
    /// Close the window now, as its close button would.
    Close,
    /// Print every painted text and where it is, for writing a script.
    Texts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Line number in the script, from 1.
    pub line: usize,
    pub source: String,
    pub command: Command,
}

#[derive(Debug, PartialEq)]
pub struct ScriptError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

pub fn parse(script: &str) -> Result<Vec<Step>, ScriptError> {
    let mut steps = Vec::new();
    for (index, raw) in script.lines().enumerate() {
        let source = raw.trim();
        if source.is_empty() || source.starts_with('#') {
            continue;
        }
        let line = index + 1;
        let command = command(source).map_err(|message| ScriptError { line, message })?;
        steps.push(Step {
            line,
            source: source.to_string(),
            command,
        });
    }
    Ok(steps)
}

fn command(source: &str) -> Result<Command, String> {
    let (name, argument) = source.split_once(' ').unwrap_or((source, ""));
    let argument = argument.trim();
    let text = || {
        if argument.is_empty() {
            Err(format!("`{name}` needs an argument"))
        } else {
            Ok(argument.to_string())
        }
    };
    let number = |value: &str| {
        value
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or_else(|| format!("`{name}`: {value:?} is not a number"))
    };
    let alone = |command| {
        if argument.is_empty() {
            Ok(command)
        } else {
            Err(format!("`{name}` takes no argument"))
        }
    };
    match name {
        "wait" => Ok(Command::Wait(number(&text()?)?)),
        "waitfor" => Ok(Command::WaitFor(text()?)),
        "waitgone" => Ok(Command::WaitGone(text()?)),
        "waitpicture" => alone(Command::WaitPicture),
        "onpicture" => Ok(Command::OnPicture(text()?)),
        "stat" => text()?
            .split_once(" = ")
            .map(|(label, value)| Command::Stat(label.trim().into(), value.trim().into()))
            .ok_or_else(|| format!("`stat` needs LABEL = VALUE, not {argument:?}")),
        "still" => Ok(Command::Still(number(&text()?)?)),
        "settle" => Ok(Command::Settle(number(&text()?)?)),
        "advances" => advances(&text()?)
            .ok_or_else(|| format!("`advances` needs COUNT FIRST..LAST, not {argument:?}")),
        "click" => Ok(Command::Click(text()?)),
        "video" => point(&text()?, name).map(|(x, y)| Command::Video(x, y)),
        "aim" => point(&text()?, name).map(|(x, y)| Command::Aim(x, y)),
        "fire" => alone(Command::Fire),
        "frame" => text()?
            .parse()
            .map(Command::Frame)
            .map_err(|_| format!("`frame` needs a frame number, not {argument:?}")),
        "key" => egui::Key::from_name(&text()?)
            .map(Command::Key)
            .ok_or_else(|| format!("unknown key {argument:?}")),
        "shot" => Ok(Command::Shot(text()?)),
        "waitfile" => Ok(Command::WaitFile(text()?)),
        "open" => Ok(Command::Open(text()?)),
        "close" => alone(Command::Close),
        "texts" => alone(Command::Texts),
        _ => Err(format!("unknown command `{name}`")),
    }
}

/// `X,Y`
fn point(argument: &str, name: &str) -> Result<(f32, f32), String> {
    let number = |v: &str| v.trim().parse::<f32>().ok().filter(|n| *n >= 0.0);
    argument
        .split_once(',')
        .and_then(|(x, y)| Some((number(x)?, number(y)?)))
        .ok_or_else(|| format!("`{name}` needs X,Y, not {argument:?}"))
}

/// `COUNT FIRST..LAST`
fn advances(argument: &str) -> Option<Command> {
    let (count, range) = argument.split_once(' ')?;
    let (first, last) = range.trim().split_once("..")?;
    let (first, last) = (first.parse().ok()?, last.parse().ok()?);
    (first <= last).then_some(Command::Advances(count.parse().ok()?, first, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_commands_and_keeps_their_line_numbers() {
        let steps = parse("# open\n\nclick Place Seed\nvideo 243, 120\n").expect("parse");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].line, 3);
        assert_eq!(steps[0].command, Command::Click("Place Seed".into()));
        assert_eq!(steps[1].command, Command::Video(243.0, 120.0));
    }

    #[test]
    fn reads_the_commands_that_check_what_the_app_does() {
        let steps =
            parse("waitpicture\nstat SET TIME = 10.0s\nstill 2\nsettle 3\nadvances 10 760..924")
                .expect("parse");
        let commands: Vec<_> = steps.into_iter().map(|s| s.command).collect();
        assert_eq!(
            commands,
            [
                Command::WaitPicture,
                Command::Stat("SET TIME".into(), "10.0s".into()),
                Command::Still(2.0),
                Command::Settle(3.0),
                Command::Advances(10, 760, 924),
            ]
        );
    }

    #[test]
    fn reads_the_name_of_a_file_to_open() {
        let steps = parse("open my clip.mp4").expect("parse");
        assert_eq!(steps[0].command, Command::Open("my clip.mp4".into()));
        assert!(parse("open").is_err());
    }

    #[test]
    fn says_which_line_is_wrong_and_why() {
        for (script, why) in [
            ("clik Track", "unknown command"),
            ("wait soon", "not a number"),
            ("video 12", "needs X,Y"),
            ("aim 1,b", "needs X,Y"),
            ("frame -1", "needs a frame number"),
            ("click", "needs an argument"),
            ("close now", "takes no argument"),
            ("key Spacebar", "unknown key"),
            ("stat REPS 3", "LABEL = VALUE"),
            ("advances 10", "COUNT FIRST..LAST"),
            ("advances 10 9..2", "COUNT FIRST..LAST"),
        ] {
            let error = parse(&format!("wait 1\n{script}")).expect_err(script);
            assert_eq!(error.line, 2, "{script}");
            assert!(error.message.contains(why), "{script}: {error}");
        }
    }

    #[test]
    fn the_kept_scripts_parse() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/gui_driver/scripts");
        for entry in std::fs::read_dir(dir).expect("scripts") {
            let path = entry.expect("entry").path();
            let script = std::fs::read_to_string(&path).expect("read");
            if let Err(error) = parse(&script) {
                panic!("{}: {error}", path.display());
            }
        }
    }
}
