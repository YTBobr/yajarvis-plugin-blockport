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
fn download(s: &Port, id: u64) -> Result<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    static SINGLE: Mutex<()> = Mutex::new(());
    let _guard = SINGLE.lock().unwrap_or_else(|e| e.into_inner());
    let arch = runtime::arch();
    let hash = if arch == "arm64" {
        "0f95f3e45d303e478712a5112d15950ec0ea1465aa3866c0d321bade3cb4cd20"
    } else {
        "1785daba9b203834d04439cc3096846577208bce24a30c7afcef4ce84a5f1a6f"
    };
    let dir = std::env::current_dir()?;
    let bin = dir.join(format!("link-{arch}"));
    let verify = |path: &Path| -> Result<bool> {
        let mut digest = Sha256::new();
        std::io::copy(&mut fs::File::open(path)?, &mut digest)?;
        Ok(format!("{:x}", digest.finalize()) == hash)
    };
    ensure!(s.lock().friend.serial == id, "Отменено");
    if bin.symlink_metadata().is_ok_and(|m| m.is_file()) && verify(&bin)? {
        return Ok(bin);
    }
    ensure!(resources().2 > 170, "Мало места для загрузки");
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("Blockport/1.3")
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 4
                && a.url().scheme() == "https"
                && matches!(
                    a.url().host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(240))
        .build()?;
    let url = format!(
        "https://github.com/YTBobr/yajarvis-plugin-blockport/releases/download/v1.2.0/blockport-link-{arch}.gz"
    );
    let r = client.get(url).send()?.error_for_status()?;
    ensure!(r.status().is_success(), "GitHub недоступен");
    let tmp = dir.join("link.tmp");
    let result = (|| -> Result<()> {
        let mut out = fs::File::create(&tmp)?;
        let mut input = flate2::read::GzDecoder::new(r.take(12 << 20));
        let mut buf = [0u8; 65536];
        let mut len = 0;
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            len += n;
            ensure!(len <= 25 << 20, "Размер файла превышен");
            ensure!(s.lock().friend.serial == id, "Отменено");
            out.write_all(&buf[..n])?;
        }
        drop(out);
        ensure!(verify(&tmp)?, "Контрольная сумма модуля не совпала");
        fs::rename(&tmp, &bin)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result?;
    Ok(bin)
}
pub fn start(s: &Port) -> Result<()> {
    let mut m = s.lock();
    ensure!(m.phase == "online" && !m.stop, "Сначала запустите сервер");
    ensure!(
        resources().1 >= 220,
        "Для подключения друга освободите 220 МБ памяти"
    );
    ensure!(
        m.friend.child.is_none() && m.friend.endpoint != "download",
        "Доступ уже включён"
    );
    m.friend.serial += 1;
    let id = m.friend.serial;
    m.friend.endpoint = "download".into();
    let port = s.clone();
    std::thread::spawn(move || {
        if download(&port, id)
            .and_then(|bin| launch(&port, id, bin))
            .is_err()
        {
            let mut m = port.lock();
            if m.friend.serial == id {
                m.friend.endpoint = "error".into();
            }
        }
    });
    Ok(())
}
fn launch(s: &Port, serial: u64, bin: std::path::PathBuf) -> Result<()> {
    let mut m = s.lock();
    ensure!(
        m.friend.serial == serial && m.phase == "online" && !m.stop && resources().1 >= 220,
        "Запуск отменён"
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
