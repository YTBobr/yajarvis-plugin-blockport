use super::*;
use std::io::{BufRead, BufReader};
use std::os::unix::{
    fs::{PermissionsExt, chown},
    process::CommandExt,
};
use std::process::{Child, Command, Stdio};

#[derive(Default)]
pub struct Link {
    child: Option<Child>,
    endpoint: String,
    serial: u64,
}
impl Link {
    pub fn close(&mut self) {
        self.serial += 1;
        self.endpoint.clear();
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    pub fn status(&self) -> &str {
        &self.endpoint
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        self.close()
    }
}
fn allowed(line: &str) -> bool {
    if let Some(id) = line.strip_prefix("https://login.tailscale.com/a/") {
        return !id.is_empty()
            && id.len() < 160
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    }
    matches!(
        line.parse::<Ipv4Addr>().map(|ip| ip.octets()),
        Ok([100, 64..=127, _, _])
    )
}
pub fn start(s: &Port) -> Result<()> {
    let mut m = s.lock();
    ensure!(m.phase == "online" && !m.stop, "Сначала запустите сервер");
    ensure!(
        resources().1 >= 220,
        "Для подключения друга освободите 220 МБ памяти"
    );
    ensure!(m.friend.child.is_none(), "Подключение уже включено");
    let bin = std::env::current_exe()?.with_file_name("friend");
    ensure!(
        bin.symlink_metadata()?.is_file(),
        "Переустановите архив Blockport"
    );
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))?;
    let dir = std::env::current_dir()?.join("tailnet");
    fs::create_dir_all(&dir)?;
    ensure!(dir.symlink_metadata()?.is_dir(), "Ошибка папки Tailscale");
    chown(&dir, Some(42168), Some(42168))?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    let mut cmd = Command::new(bin);
    cmd.arg(local()?.to_string())
        .current_dir(&dir)
        .env_clear()
        .env("HOME", &dir)
        .env("GOMEMLIMIT", "48MiB")
        .env("GOMAXPROCS", "2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setgroups(0, std::ptr::null()) != 0
                || libc::setgid(42168) != 0
                || libc::setuid(42168) != 0
                || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            libc::umask(0o077);
            Ok(())
        });
    }
    let mut child = cmd.spawn().context("Не удалось запустить Tailscale")?;
    let reader = BufReader::new(child.stdout.take().unwrap());
    m.friend.child = Some(child);
    m.friend.endpoint = "waiting".into();
    m.friend.serial += 1;
    let id = m.friend.serial;
    let port = s.clone();
    std::thread::spawn(move || {
        for line in reader.lines().map_while(Result::ok) {
            let mut m = port.lock();
            if m.friend.serial != id {
                return;
            }
            if allowed(&line) {
                m.friend.endpoint = line
            }
        }
        let mut m = port.lock();
        if m.friend.serial == id {
            m.friend.close();
            m.friend.endpoint = "error".into();
        }
    });
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_output() {
        assert!(
            allowed("100.64.5.4")
                && allowed("100.127.1.1")
                && allowed("https://login.tailscale.com/a/demo")
        );
        for bad in [
            "127.0.0.1",
            "100.128.0.1",
            "https://login.tailscale.com/a/x?q",
            "javascript:alert(1)",
            "https://fake.com/a/x",
        ] {
            assert!(!allowed(bad))
        }
    }
}
