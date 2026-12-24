//! Piper, a simpler and quicker voice: a program of its own, downloaded the
//! first time one of its voices is picked.

use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use anyhow::{Context, Result, bail};

use super::{File, Speaker, Speech, for_this_computer, unpacked, wav};

/// Piper itself, packed.
pub const PROGRAM: Option<File> = for_this_computer(
    File {
        name: "piper-2023.11.14-2-x86_64.tar.gz",
        url: "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_x86_64.tar.gz",
        sha256: "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992",
        kb: 26_460,
    },
    File {
        name: "piper-2023.11.14-2-aarch64.tar.gz",
        url: "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_aarch64.tar.gz",
        sha256: "fea0fd2d87c54dbc7078d0f878289f404bd4d6eea6e7444a77835d1537ab88eb",
        kb: 26_000,
    },
);

/// A running Piper: a line of JSON in, the path of the finished WAV out.
pub struct Piper {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Piper {
    pub fn start(archive: &Path, model: &Path) -> Result<Self> {
        let program = unpacked(archive, "piper")?.join("piper");
        let mut child = Command::new(program)
            .arg("--model")
            .arg(model)
            .args(["--json-input", "--quiet", "--sentence_silence", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("couldn't start Piper")?;
        let stdin = child.stdin.take().context("no way to talk to Piper")?;
        let stdout = BufReader::new(child.stdout.take().context("no way to hear Piper")?);
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }
}

impl Speaker for Piper {
    fn say(&mut self, text: &str) -> Result<Speech> {
        let out = std::env::temp_dir().join("loski-reply.wav");
        let line = serde_json::json!({ "text": text, "output_file": out });
        writeln!(self.stdin, "{line}").context("Piper stopped")?;
        self.stdin.flush().context("Piper stopped")?;
        let mut done = String::new();
        if self.stdout.read_line(&mut done)? == 0 {
            bail!("Piper stopped");
        }
        let bytes = std::fs::read(&out).context("Piper's reply went missing")?;
        let _ = std::fs::remove_file(&out);
        wav::read(&bytes).context("Piper's reply couldn't be read")
    }
}

impl Drop for Piper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
