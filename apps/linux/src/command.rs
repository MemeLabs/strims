// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What a message typed into the composer does.

/// A chat command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Send this body to the room.
    Send(String),
    Help,
    Ignore {
        alias: String,
        duration: String,
    },
    Unignore(String),
    Highlight(String),
    Unhighlight(String),
    MaxLines(u32),
    Mute {
        alias: String,
        duration: String,
        message: String,
    },
    Unmute(String),
    TimestampFormat(String),
    Tag {
        alias: String,
        color: String,
    },
    Untag(String),
    Whisper {
        alias: String,
        body: String,
    },
    Exit,
    HideEmote(String),
    UnhideEmote(String),
    ResetConfig,
    /// Not a command, or one missing an argument: what to tell the user.
    Invalid(String),
}

/// The commands the composer completes, and what each takes.
pub const COMMANDS: &[(&str, &str)] = &[
    ("help", ""),
    ("me", "action"),
    ("spoiler", "text"),
    ("whisper", "name message"),
    ("ignore", "name [duration]"),
    ("unignore", "name"),
    ("highlight", "name"),
    ("unhighlight", "name"),
    ("tag", "name color"),
    ("untag", "name"),
    ("mute", "name [duration] [reason]"),
    ("unmute", "name"),
    ("hideemote", "emote"),
    ("unhideemote", "emote"),
    ("maxlines", "count"),
    ("timestampformat", "format"),
    ("resetconfig", ""),
    ("exit", ""),
];

/// Parses a composed message.
pub fn parse(body: &str) -> Command {
    let Some(command) = body.strip_prefix('/') else {
        return Command::Send(body.to_owned());
    };
    let (name, rest) = split(command);
    let name = name.to_lowercase();
    let (first, second) = split(rest);
    let missing = |what: &str| Command::Invalid(format!("/{name} needs {what}"));
    let alias = |f: fn(String) -> Command| match first {
        "" => missing("a name"),
        a => f(a.to_owned()),
    };
    match name.as_str() {
        "help" => Command::Help,
        "me" if rest.is_empty() => missing("some text"),
        "me" => Command::Send(format!("/me {rest}")),
        "spoiler" if rest.is_empty() => missing("some text"),
        "spoiler" => Command::Send(format!("|| {rest} ||")),
        "whisper" | "w" | "message" | "msg" | "tell" | "t" | "notify" => {
            if first.is_empty() || second.is_empty() {
                return missing("a name and a message");
            }
            Command::Whisper {
                alias: first.to_owned(),
                body: second.to_owned(),
            }
        }
        "ignore" if first.is_empty() => missing("a name"),
        "ignore" => Command::Ignore {
            alias: first.to_owned(),
            duration: second.to_owned(),
        },
        "unignore" => alias(Command::Unignore),
        "highlight" => alias(Command::Highlight),
        "unhighlight" => alias(Command::Unhighlight),
        "tag" if first.is_empty() || second.is_empty() => missing("a name and a color"),
        "tag" => Command::Tag {
            alias: first.to_owned(),
            color: second.to_owned(),
        },
        "untag" => alias(Command::Untag),
        "mute" if first.is_empty() => missing("a name"),
        "mute" => {
            let (duration, message) = split(second);
            Command::Mute {
                alias: first.to_owned(),
                duration: duration.to_owned(),
                message: message.to_owned(),
            }
        }
        "unmute" => alias(Command::Unmute),
        "hideemote" => alias(Command::HideEmote),
        "unhideemote" => alias(Command::UnhideEmote),
        "maxlines" => match first.parse() {
            Ok(n) if n > 0 => Command::MaxLines(n),
            _ => missing("a count"),
        },
        "timestampformat" if rest.is_empty() => missing("a format"),
        "timestampformat" => Command::TimestampFormat(rest.to_owned()),
        "resetconfig" => Command::ResetConfig,
        "exit" => Command::Exit,
        _ => Command::Invalid(format!("There's no /{name} command")),
    }
}

/// The first word, and what follows it.
fn split(s: &str) -> (&str, &str) {
    let s = s.trim();
    s.split_once(char::is_whitespace)
        .map_or((s, ""), |(a, b)| (a, b.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_take_their_arguments_and_the_rest_of_the_line() {
        let s = str::to_owned;
        for (body, command) in [
            ("hello /me", Command::Send(s("hello /me"))),
            ("/me waves  back", Command::Send(s("/me waves  back"))),
            ("/spoiler he dies", Command::Send(s("|| he dies ||"))),
            (
                "/W bob hi there",
                Command::Whisper {
                    alias: s("bob"),
                    body: s("hi there"),
                },
            ),
            (
                "/mute bob 10m being loud",
                Command::Mute {
                    alias: s("bob"),
                    duration: s("10m"),
                    message: s("being loud"),
                },
            ),
            (
                "/ignore bob",
                Command::Ignore {
                    alias: s("bob"),
                    duration: s(""),
                },
            ),
            ("/maxlines 500", Command::MaxLines(500)),
            ("/exit", Command::Exit),
        ] {
            assert_eq!(parse(body), command, "{body}");
        }
    }

    #[test]
    fn a_command_that_cant_run_is_never_sent_to_the_room() {
        for body in [
            "/",
            "/nope",
            "/whisper bob",
            "/tag bob",
            "/mute",
            "/maxlines x",
            "/me",
        ] {
            assert!(matches!(parse(body), Command::Invalid(_)), "{body}");
        }
    }
}
