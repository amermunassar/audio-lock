use audiolock_engine::{Command, LockMode};

pub const HELP: &str = "\
Audio Lock console prototype

  audiolock-console status
      Lists devices, levels and apps. Changes nothing.

  audiolock-console watch
      Prints audio changes as they happen. Changes nothing.

  audiolock-console lock --allow-changes [--mic-level [PERCENT]] [--output] [--mic] [--aggressive]
      Holds the chosen settings until Ctrl+C, then puts the originals back.
      --mic-level 80   Set the default mic to 80% and keep it there.
      --mic-level      Keep the default mic at the level it has now.
      --output         Keep the current default output device.
      --mic            Keep the current default mic device.
      --aggressive     Keep fighting instead of backing off for 60 seconds.";

#[derive(Debug, PartialEq)]
pub enum Mode {
    Help,
    Status,
    Watch,
    Lock,
}

#[derive(Debug, PartialEq)]
pub struct Args {
    pub mode: Mode,
    /// `Some(None)` keeps the level the mic has now.
    mic_level: Option<Option<u32>>,
    output: bool,
    mic: bool,
    aggressive: bool,
}

impl Args {
    pub fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut args = args.peekable();
        let mut parsed = Self {
            mode: Mode::Help,
            mic_level: None,
            output: false,
            mic: false,
            aggressive: false,
        };
        parsed.mode = match args.next().as_deref() {
            None | Some("help" | "--help" | "-h") => return Ok(parsed),
            Some("status") => Mode::Status,
            Some("watch") => Mode::Watch,
            Some("lock") => Mode::Lock,
            Some(other) => return Err(format!("Unknown command: {other}\n\n{HELP}")),
        };
        let mut allowed = false;
        while let Some(arg) = args.next() {
            if parsed.mode != Mode::Lock {
                return Err(format!("This command takes no options: {arg}"));
            }
            match arg.as_str() {
                "--allow-changes" => allowed = true,
                "--output" => parsed.output = true,
                "--mic" => parsed.mic = true,
                "--aggressive" => parsed.aggressive = true,
                "--mic-level" => {
                    let value = args.next_if(|next| !next.starts_with("--"));
                    let percent = value.map(|v| match v.trim_end_matches('%').parse() {
                        Ok(p @ 0..=100) => Ok(p),
                        _ => Err(format!("Not a percentage from 0 to 100: {v}")),
                    });
                    parsed.mic_level = Some(percent.transpose()?);
                }
                _ => return Err(format!("Unknown option: {arg}\n\n{HELP}")),
            }
        }
        if parsed.mode == Mode::Lock {
            if !allowed {
                return Err("This changes audio settings. Add --allow-changes to go ahead.".into());
            }
            if parsed.mic_level.is_none() && !parsed.output && !parsed.mic {
                return Err("Choose what to lock: --mic-level, --output or --mic.".into());
            }
        }
        Ok(parsed)
    }

    pub fn commands(&self) -> Vec<Command> {
        let mut commands = Vec::new();
        if self.aggressive {
            commands.push(Command::SetMicMode {
                mode: LockMode::Aggressive,
            });
        }
        commands.push(Command::FirstRun {
            output: self.output,
            mic: self.mic,
            mic_level: self.mic_level.is_some(),
        });
        if let Some(Some(percent)) = self.mic_level {
            commands.push(Command::SetMicLevel {
                device: None,
                level: percent as f32 / 100.0,
            });
        }
        commands
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Args, String> {
        Args::parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn changes_need_the_flag() {
        assert!(parse("lock --mic-level 80")
            .unwrap_err()
            .contains("--allow-changes"));
        assert!(parse("lock --allow-changes")
            .unwrap_err()
            .contains("Choose"));
        assert!(parse("status --allow-changes").is_err());
        assert_eq!(parse("").unwrap().mode, Mode::Help);
        assert_eq!(parse("watch").unwrap().mode, Mode::Watch);
    }

    #[test]
    fn levels() {
        let level = |line| parse(line).map(|a| a.mic_level);
        assert_eq!(
            level("lock --allow-changes --mic-level 80%"),
            Ok(Some(Some(80)))
        );
        assert_eq!(
            level("lock --mic-level --output --allow-changes"),
            Ok(Some(None))
        );
        assert!(level("lock --allow-changes --mic-level 101").is_err());
        assert!(level("lock --allow-changes --mic-level loud").is_err());
    }
}
