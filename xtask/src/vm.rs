//! Throwaway quickemu guests: boot an overlay of a base image, reach it over
//! ssh, move source in and reports out, shut it down.

use crate::{status, warn_if_failed};
use anyhow::{Context, Result, bail, ensure};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `$RESONANCE_E2E_HOME` (default `~/.cache/resonance-e2e`).
pub(crate) fn home() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("RESONANCE_E2E_HOME") {
        return Ok(dir.into());
    }
    let home = std::env::var_os("HOME").context("neither RESONANCE_E2E_HOME nor HOME is set")?;
    Ok(PathBuf::from(home).join(".cache/resonance-e2e"))
}

/// Memory of a test guest. One guest runs at a time, and the host's memory guard ends the
/// largest process when a tenth of its memory is all that is free: 8 GB leaves room above that.
pub(crate) const RAM: &str = "8G";

/// The ssh key authorised in the guest images (created by `image`, or
/// `$RESONANCE_E2E_SSH_KEY` for a hand-made image).
pub(crate) fn ssh_key() -> Result<PathBuf> {
    std::env::var_os("RESONANCE_E2E_SSH_KEY").map_or_else(
        || Ok(home()?.join("ssh/id_ed25519")),
        |key| Ok(PathBuf::from(key)),
    )
}

fn free_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}

pub(crate) struct Guest {
    dir: PathBuf,
    name: String,
    port: u16,
    user: &'static str,
    key: PathBuf,
}

impl Guest {
    /// Boot `<conf>` (a quickemu conf in `dir`) headless on a free ssh port.
    pub(crate) fn boot(dir: &Path, name: &str, user: &'static str) -> Result<Self> {
        let key = ssh_key()?;
        let port = free_port()?;
        let ok = Command::new("quickemu")
            .current_dir(dir)
            .args([
                "--vm",
                &format!("{name}.conf"),
                "--display",
                "none",
                "--ssh-port",
            ])
            .arg(port.to_string())
            .stdout(std::fs::File::create(dir.join("quickemu.log"))?)
            .stderr(Stdio::inherit())
            .status()
            .context("run quickemu (is it installed?)")?
            .success();
        ensure!(ok, "quickemu failed to start {name}");
        Ok(Self {
            dir: dir.to_path_buf(),
            name: name.into(),
            port,
            user,
            key,
        })
    }

    fn ssh_cmd(&self) -> Command {
        let mut c = Command::new("ssh");
        c.args(["-i"])
            .arg(&self.key)
            .args(["-p", &self.port.to_string()])
            .args([
                "-o",
                "StrictHostKeyChecking=no",
                "-o",
                "UserKnownHostsFile=/dev/null",
                "-o",
                "LogLevel=ERROR",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "BatchMode=yes",
            ])
            .arg(format!("{}@127.0.0.1", self.user));
        c
    }

    pub(crate) fn alive(&self) -> bool {
        std::fs::read_to_string(self.dir.join(format!("{}/{}.pid", self.name, self.name)))
            .ok()
            .and_then(|p| p.trim().parse::<u32>().ok())
            .is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists())
    }

    /// Start the guest again on the same disk and ssh port (an unattended Windows install
    /// powers the machine off at the end of a setup phase instead of rebooting it).
    fn relaunch(&self) {
        let mut quickemu = Command::new("quickemu");
        quickemu
            .current_dir(&self.dir)
            .args([
                "--vm",
                &format!("{}.conf", self.name),
                "--display",
                "none",
                "--ssh-port",
            ])
            .arg(self.port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // `wait_ssh` calls this again until the guest answers or its deadline passes.
        warn_if_failed(status(&mut quickemu));
    }

    pub(crate) fn wait_ssh(&self, timeout: Duration) -> Result<()> {
        let end = Instant::now() + timeout;
        loop {
            if !self.alive() {
                eprintln!("guest {} is not running; starting it again", self.name);
                self.relaunch();
            }
            let up = self
                .ssh_cmd()
                .arg("echo up")
                .stderr(Stdio::null())
                .output()
                .is_ok_and(|o| o.status.success());
            if up {
                return Ok(());
            }
            ensure!(
                Instant::now() < end,
                "guest {} did not answer ssh in time",
                self.name
            );
            std::thread::sleep(Duration::from_secs(5));
        }
    }

    /// Run a command line in the guest's shell; true on exit code 0.
    pub(crate) fn run(&self, cmd: &str) -> Result<bool> {
        Ok(self.ssh_cmd().arg(cmd).status()?.success())
    }

    pub(crate) fn output(&self, cmd: &str) -> Result<String> {
        let o = self.ssh_cmd().arg(cmd).output()?;
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// Copy tracked + untracked-not-ignored files of `root` into `dest` in the
    /// guest as a tar stream. `-m` stamps files with the guest's clock: host
    /// mtimes ahead of or behind the guest's would otherwise make cargo think
    /// stale outputs are fresh.
    pub(crate) fn sync_source(&self, root: &Path, dest: &str) -> Result<()> {
        let list = Command::new("git")
            .current_dir(root)
            .args(["ls-files", "-z", "-c", "-o", "--exclude-standard"])
            .output()?;
        ensure!(list.status.success(), "git ls-files failed");
        let files: Vec<&[u8]> = list
            .stdout
            .split(|&b| b == 0)
            .filter(|f| !f.is_empty() && root.join(String::from_utf8_lossy(f).as_ref()).is_file())
            .collect();
        let mut names = Vec::new();
        for f in files {
            names.extend_from_slice(f);
            names.push(b'\n');
        }
        let mut tar = Command::new("tar")
            .current_dir(root)
            .args(["-cf", "-", "-T", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        tar.stdin
            .take()
            .context("tar has no stdin")?
            .write_all(&names)?;
        let mut untar = self
            .ssh_cmd()
            .arg(format!("tar -xmf - -C {dest}"))
            .stdin(tar.stdout.take().context("tar has no stdout")?)
            .spawn()?;
        ensure!(
            untar.wait()?.success(),
            "extracting source in the guest failed"
        );
        ensure!(tar.wait()?.success(), "tar of the source failed");
        Ok(())
    }

    /// Copy the guest directory `remote` into `local` as a tar stream.
    pub(crate) fn pull(&self, remote: &str, local: &Path) -> Result<()> {
        std::fs::create_dir_all(local)?;
        let mut src = self
            .ssh_cmd()
            .arg(format!("tar -cf - -C {remote} ."))
            .stdout(Stdio::piped())
            .spawn()?;
        let ok = Command::new("tar")
            .args(["-xmf", "-", "-C"])
            .arg(local)
            .stdin(src.stdout.take().context("ssh has no stdout")?)
            .status()?
            .success();
        src.wait()?;
        ensure!(ok, "pulling {remote} failed");
        Ok(())
    }

    /// Ask the guest to power off, then make sure the qemu process is gone.
    pub(crate) fn shutdown(&self, shutdown_cmd: &str) {
        warn_if_failed(status(self.ssh_cmd().arg(shutdown_cmd)));
        let pid_file = self.dir.join(format!("{}/{}.pid", self.name, self.name));
        let end = Instant::now() + Duration::from_secs(90);
        while Instant::now() < end {
            let alive = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|p| p.trim().parse::<u32>().ok())
                .is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists());
            if !alive {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        if let Ok(p) = std::fs::read_to_string(&pid_file) {
            warn_if_failed(status(Command::new("kill").arg(p.trim())));
        }
    }
}

pub(crate) fn qemu_img(args: &[&str]) -> Result<()> {
    if !Command::new("qemu-img").args(args).status()?.success() {
        bail!("qemu-img {args:?} failed");
    }
    Ok(())
}
