use anyhow::Result;
use portable_pty::{CommandBuilder, PtyPair, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

pub type PtyWriter = Arc<Mutex<Box<dyn Write + Send>>>;

pub struct PtyManager {
    pair: PtyPair,
    reader: Arc<Mutex<Box<dyn Read + Send>>>,
    writer: PtyWriter,
}

impl PtyManager {
    pub fn new(cols: u16, rows: u16) -> Result<Self> {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        Ok(Self {
            pair,
            reader: Arc::new(Mutex::new(reader)),
            writer: Arc::new(Mutex::new(writer)),
        })
    }

    /// Spawn the user's default shell.
    pub fn spawn_shell(&self) -> Result<()> {
        self.spawn_program(None, None)
    }

    /// Spawn a specific program (or the shell if `command` is None).
    /// `working_dir` sets the initial CWD of the spawned process.
    pub fn spawn_program(&self, command: Option<&str>, working_dir: Option<&str>) -> Result<()> {
        let cmd_str = command
            .map(|s| s.to_string())
            .unwrap_or_else(|| std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string()));
        let mut cmd = CommandBuilder::new(&cmd_str);
        if let Some(dir) = working_dir {
            cmd.cwd(dir);
        }
        self.pair.slave.spawn_command(cmd)?;
        Ok(())
    }

    pub fn write(&self, bytes: &[u8]) -> Result<()> {
        let mut w = self.writer.lock().unwrap();
        w.write_all(bytes)?;
        w.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.pair.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }

    pub fn reader(&self) -> Arc<Mutex<Box<dyn Read + Send>>> {
        self.reader.clone()
    }

    pub fn writer(&self) -> PtyWriter {
        self.writer.clone()
    }
}
