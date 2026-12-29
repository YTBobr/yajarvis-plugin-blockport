use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse},
    routing::{get, post},
};
use jarvis_plugin_sdk::{Plugin, Response, Value, json, process};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
mod friend;
mod runtime;
mod server;
const PORT: u16 = 8786;
#[derive(Default)]
struct Model {
    phase: String,
    msg: String,
    version: String,
    rss: u64,
    since: Option<Instant>,
    cmd: Option<std::sync::mpsc::Sender<String>>,
    sessions: Vec<(Instant, String)>,
    stop: bool,
    log: std::collections::VecDeque<String>,
    address: String,
    listener: bool,
    friend: friend::Link,
}
#[derive(Clone, Default)]
struct Port(Arc<Mutex<Model>>);
impl Port {
    fn lock(&self) -> std::sync::MutexGuard<'_, Model> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn update(&self, s: &str) {
        self.lock().msg = s.into()
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.lock().stop, "Действие отменено");
        Ok(())
    }
    fn issue(&self) -> Result<String> {
        let mut bytes = [0u8; 24];
        fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let ip = local()?;
        let mut m = self.lock();
        if !m.listener {
            let socket =
                std::net::TcpListener::bind((ip, PORT)).context("Порт панели 8786 занят")?;
            socket.set_nonblocking(true)?;
            let tcp = tokio::net::TcpListener::from_std(socket)?;
            let app=Router::new().route("/",get(||async{([("cache-control","no-store"),("x-frame-options","DENY"),("referrer-policy","no-referrer"),("content-security-policy","default-src 'self'; connect-src 'self' https://api.modrinth.com; img-src 'self' https://cdn.modrinth.com data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'")],Html(include_str!("../web/index.html")))}))
            .route("/api",post(api)).layer(axum::extract::DefaultBodyLimit::max(528384)).with_state(self.clone());
            tokio::spawn(async move {
                let _ =
                    axum::serve(tcp, app.into_make_service_with_connect_info::<SocketAddr>()).await;
            });
            m.listener = true;
            m.address = ip.to_string();
        }
        ensure!(
            m.address == ip.to_string(),
            "Адрес изменился. Перезапустите плагин."
        );
        m.sessions.retain(|(t, _)| t.elapsed().as_secs() < 21600);
        if m.sessions.len() >= 4 {
            m.sessions.remove(0);
        }
        m.sessions.push((Instant::now(), token.clone()));
        Ok(format!("http://{ip}:{PORT}/#{token}"))
    }
    fn voice(&self, text: &str) -> Result<Option<String>> {
        let cmd = text.strip_suffix(" майнкрафт").unwrap_or(text);
        let phase = self.lock().phase.clone();
        let reply = match cmd {
            "включи сервер" | "запусти сервер" => {
                if phase == "online" {
                    "Сервер уже работает.".into()
                } else if phase != "idle" {
                    "Сейчас выполняется другая задача.".into()
                } else {
                    let mut q: Value = if Path::new("last-launch.json").is_file() {
                        serde_json::from_slice(&fs::read("last-launch.json")?)?
                    } else {
                        let owner = fs::read_to_string("owner.nick")
                            .context("Сначала запустите сервер из панели с вашим ником")?;
                        ensure!(server::player(owner.trim()), "Укажите ник в панели");
                        json!({"version":"1.12.2","players":1,"users":owner.trim(),"view":2,"lite":true,"flat":true,"mode":"creative","difficulty":"peaceful"})
                    };
                    let v = runtime::id(&q)?;
                    ensure!(runtime::ready(v), "Подготовьте версию сервера в панели");
                    ensure!(
                        server::capacity(v, resources().1) > 0,
                        "Не хватает свободной памяти"
                    );
                    q["op"] = json!("start");
                    q["share"] = json!(false);
                    q["eula"] = json!(false);
                    dispatch(self.clone(), q)?;
                    "Запускаю сервер Майнкрафт.".into()
                }
            }
            "выключи сервер" | "останови сервер" => match phase.as_str()
            {
                "online" | "starting" => {
                    self.send("stop")?;
                    "Сохраняю мир и выключаю сервер.".into()
                }
                "idle" => "Сервер уже выключен.".into(),
                "stopping" => "Уже сохраняю мир.".into(),
                _ => "Идёт подготовка. Повторите после запуска.".into(),
            },
            "статус сервера" | "статус майнкрафта" | "как там майнкрафт" => {
                match phase.as_str() {
                    "online" => "Сервер работает.",
                    "idle" => "Сервер выключен.",
                    "stopping" => "Сохраняю мир.",
                    _ => "Сервер готовится к запуску.",
                }
                .into()
            }
            _ => return Ok(None),
        };
        Ok(Some(reply))
    }
    fn summary(&self) -> String {
        let m = self.lock();
        format!(
            "Сервер {}. {}. Доступно {} МБ памяти.",
            m.version,
            m.msg,
            resources().1
        )
    }
    fn send(&self, c: &str) -> Result<()> {
        let mut m = self.lock();
        if c == "stop" {
            m.stop = true;
            if m.phase == "busy" {
                m.msg = "Отмена после текущего шага".into();
                return Ok(());
            }
        }
        ensure!(
            m.phase == "online" || (c == "stop" && m.phase == "starting"),
            "Сервер не запущен"
        );
        m.cmd.as_ref().context("Нет связи с Java")?.send(c.into())?;
        if c == "stop" {
            m.phase = "stopping".into();
            m.msg = "Сохраняю мир".into();
        }
        Ok(())
    }
}
fn local() -> Result<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.connect("192.0.2.1:9")?;
    match s.local_addr()?.ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() => Ok(ip),
        _ => bail!("Нужна домашняя сеть IPv4"),
    }
}
fn station() -> &'static jarvis_station::model::Model {
    static NAME: std::sync::OnceLock<jarvis_station::model::Model> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
        let cfg = read("/system/vendor/quasar/quasar.cfg");
        let kind = cfg
            .split_once("\"deviceType\"")
            .and_then(|(_, s)| s.split_once(':'))
            .and_then(|(_, v)| v.split('"').nth(1))
            .unwrap_or("");
        jarvis_station::model::detect(
            &read("/proc/device-tree/compatible"),
            &read("/proc/device-tree/amlogic-dt-id"),
            kind,
            &read("/proc/device-tree/model"),
        )
    })
}
fn resources() -> (u64, u64, u64) {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mem = |k: &str| {
        text.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024
    };
    let disk = unsafe {
        let mut b: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c".".as_ptr(), &mut b) == 0 {
            b.f_bavail as u64 * b.f_frsize as u64 / 1048576
        } else {
            0
        }
    };
    (mem("MemTotal:"), mem("MemAvailable:"), disk)
}
impl Plugin for Port {
    fn request(&self, method: &str, p: Value) -> Response<'_> {
        let reply = match method {
            "panel.action" => json!({"message":match p["action"].as_str(){
                Some("panel")=>self.issue().unwrap_or_else(|e|e.to_string()),
                Some("stop")=>self.send("stop").map(|_|"Запрошена остановка".into()).unwrap_or_else(|e|e.to_string()),
                _=>self.summary()}}),
            "command" => match self.voice(p.as_str().unwrap_or("")) {
                Ok(Some(reply)) => json!(reply),
                Ok(None) => Value::Null,
                Err(e) => json!(e.to_string()),
            },
            _ => Value::Null,
        };
        Box::pin(async move { Ok(reply) })
    }
    fn stop(&self) {
        let _ = self.send("stop");
    }
}
async fn api(
    State(s): State<Port>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Json(q): Json<Value>,
) -> axum::response::Response {
    let valid = {
        let m = s.lock();
        let host = format!("{}:{}", m.address, PORT);
        matches!(peer.ip(),std::net::IpAddr::V4(ip) if ip.is_private())
            && h.get("host").and_then(|a| a.to_str().ok()) == Some(&host)
            && h.get("origin")
                .is_none_or(|o| o == format!("http://{host}").as_str())
            && m.sessions.iter().any(|(t, k)| {
                t.elapsed().as_secs() < 21600
                    && h.get("x-blockport").is_some_and(|x| x == k.as_str())
            })
    };
    if !valid {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if q["op"] == "mod-download" {
        let q = q.clone();
        let data = tokio::task::spawn_blocking(move || mod_download(&q)).await;
        return match data {
            Ok(Ok((name, bytes))) => (
                [
                    ("content-type", "application/java-archive"),
                    (
                        "content-disposition",
                        &format!("attachment; filename=\"{name}\""),
                    ),
                ],
                bytes,
            )
                .into_response(),
            _ => (
                StatusCode::BAD_REQUEST,
                "Не удалось проверить и скачать мод. Проверьте версию и совместимость.",
            )
                .into_response(),
        };
    }
    if q["op"] == "textures" {
        return (
            [
                ("content-type", "application/zip"),
                (
                    "content-disposition",
                    "attachment; filename=CraftNet-8x.zip",
                ),
            ],
            include_bytes!("../CraftNet-8x.zip").as_slice(),
        )
            .into_response();
    }
    if q["op"] == "export" {
        if let Ok(v) = runtime::id(&q) {
            if let Ok(f) = tokio::fs::File::open(format!("backups/{v}.tar.gz")).await {
                return (
                    [
                        ("content-type", "application/gzip"),
                        ("content-disposition", "attachment; filename=world.tar.gz"),
                    ],
                    Body::from_stream(tokio_util::io::ReaderStream::new(f)),
                )
                    .into_response();
            }
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    let r = tokio::task::spawn_blocking(move || dispatch(s, q))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Ошибка задачи")));
    Json(r.unwrap_or_else(|e| json!({"error":format!("{e:#}")}))).into_response()
}
fn mod_download(q: &Value) -> Result<(String, Vec<u8>)> {
    use sha2::{Digest, Sha512};
    let project = q["project"].as_str().unwrap_or("");
    let version = q["game"].as_str().unwrap_or("");
    let loader = q["loader"].as_str().unwrap_or("");
    ensure!(
        !project.is_empty()
            && project.len() <= 64
            && project
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "Неверный проект"
    );
    ensure!(runtime::valid_version(version), "Неверная версия");
    ensure!(
        matches!(
            loader,
            "forge" | "fabric" | "quilt" | "neoforge" | "paper" | "spigot" | "bukkit"
        ),
        "Выберите загрузчик"
    );
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("CraftNet/2.1 github.com/YTBobr/yajarvis-plugin-blockport")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .build()?;
    let url = format!("https://api.modrinth.com/v2/project/{project}/version");
    let versions: Value = client
        .get(url)
        .query(&[
            ("game_versions", serde_json::to_string(&[version])?),
            ("loaders", serde_json::to_string(&[loader])?),
        ])
        .send()?
        .error_for_status()?
        .json()?;
    let item = versions
        .as_array()
        .context("Нет версии")?
        .iter()
        .find(|v| v["status"] == "listed")
        .context("Подходящая версия не найдена")?;
    let file = item["files"]
        .as_array()
        .context("Нет файла")?
        .iter()
        .find(|f| f["primary"] == true)
        .context("Нет основного файла")?;
    let name = file["filename"].as_str().unwrap_or("");
    ensure!(
        name.ends_with(".jar")
            && name.len() <= 120
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+')),
        "Неподдерживаемое имя файла"
    );
    let url = file["url"].as_str().unwrap_or("");
    let u = reqwest::Url::parse(url)?;
    ensure!(
        u.scheme() == "https" && u.host_str() == Some("cdn.modrinth.com"),
        "Неизвестный источник"
    );
    let size = file["size"].as_u64().unwrap_or(0);
    ensure!(size > 0 && size <= 64 * 1024 * 1024, "Недопустимый размер");
    let expected = file["hashes"]["sha512"].as_str().unwrap_or("");
    let mut bytes = Vec::new();
    client
        .get(u)
        .send()?
        .error_for_status()?
        .take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == size && format!("{:x}", Sha512::digest(&bytes)) == expected,
        "Ошибка контрольной суммы"
    );
    Ok((name.into(), bytes))
}

fn dispatch(s: Port, q: Value) -> Result<Value> {
    let op = q["op"].as_str().unwrap_or("");
    match op {
        "library" => {
            let v = runtime::id(&q)?;
            {
                let mut m = s.lock();
                ensure!(m.phase == "idle", "Сначала остановите сервер");
                m.phase = "busy".into();
                m.stop = false;
            }
            let result = server::library(&s, v, &q);
            let mut m = s.lock();
            m.phase = "idle".into();
            m.msg = if result.is_ok() {
                "Библиотека обновлена".into()
            } else {
                "Проверьте библиотеку".into()
            };
            return result;
        }
        "ring" => {
            let phase = s.lock().phase.clone();
            fs::write("panel-ring", &phase)?;
        }
        "inventory" => return server::inventory(runtime::id(&q)?),
        "friend-on" => friend::start(&s)?,
        "friend-off" => s.lock().friend.close(),
        "status" => {
            let (total, available, free) = resources();
            let m = s.lock();
            return Ok(
                json!({"owner":fs::read_to_string("owner.nick").ok().map(|n|n.trim().to_owned()).filter(|n|server::player(n)),"model":station().name,"device":station().id,"friend":m.friend.status(),"total":total,"available":available,"disk":free,"ip":m.address,"phase":m.phase,"msg":m.msg,"version":m.version,"age":m.since.map(|i|i.elapsed().as_secs()),"rss":m.rss,"log":m.log,"arch":runtime::arch(),"accepted":Path::new("eula.accepted").exists(),"installed":runtime::installed(),"lightheap":server::limit_heap(station().id,"1.12.2",1,server::capacity("1.12.2",available)),"duoheap":server::limit_heap(station().id,"1.12.2",2,server::capacity("1.12.2",available)),"maxheap":server::budget(available),"cores":std::thread::available_parallelism().map_or(1,|v|v.get())}),
            );
        }
        "remove" => {
            let v = runtime::id(&q)?;
            ensure!(q["confirm"] == v, "Подтвердите удаление");
            let mut m = s.lock();
            ensure!(
                m.phase == "idle",
                "Остановите сервер и дождитесь завершения"
            );
            ensure!(runtime::ready(v), "Версия не установлена");
            m.msg = runtime::remove_downloads(Path::new("."), v, q["cleanup"] == true)?;
        }
        "catalog" => return runtime::catalog(),
        "files" => return server::files(runtime::id(&q)?, q["path"].as_str().unwrap_or("")),
        "console" => {
            let line = q["text"]
                .as_str()
                .unwrap_or("")
                .trim()
                .trim_start_matches('/');
            ensure!(
                server::allowed_console(line),
                "Введите команду до 200 символов в одну строку"
            );
            if line == "stop" {
                s.send("stop")?
            } else {
                s.send(line)?
            }
        }
        "chat" => {
            let line = format!("say {}", q["text"].as_str().unwrap_or("").trim());
            ensure!(
                server::allowed_console(&line),
                "До 160 символов без @ и переносов строки"
            );
            s.send(&line)?;
        }
        "list" | "stop" | "save-all" => s.send(op)?,
        "quick" | "prepare" | "start" | "backup" | "refresh" | "check" => {
            let v = runtime::id(&q)?.to_owned();
            let mut m = s.lock();
            ensure!(m.phase == "idle", "Уже выполняется другая задача");
            if matches!(op, "start" | "quick") {
                ensure!(
                    q["eula"] == true || Path::new("eula.accepted").exists(),
                    "Подтвердите EULA Minecraft"
                );
                server::check_party(&q)?;
                if op == "quick" {
                    ensure!(
                        q["users"]
                            .as_str()
                            .is_some_and(|s| s.split(',').count() <= 2
                                && s.split(',').all(|u| server::player(u.trim()))),
                        "Введите ник Java Edition"
                    );
                    ensure!(
                        server::capacity(&v, resources().1) > 0,
                        "Недостаточно свободной памяти. Нажмите 03"
                    );
                } else {
                    ensure!(runtime::ready(&v), "Сначала подготовьте сервер");
                }
                if q["eula"] == true {
                    fs::write("eula.accepted", "https://www.minecraft.net/eula\n")?;
                }
            }
            m.phase = "busy".into();
            m.msg = "Подготовка".into();
            m.stop = false;
            m.version = v.clone();
            m.log.clear();
            drop(m);
            std::thread::spawn(move || {
                let result = match q["op"].as_str() {
                    Some("refresh") => runtime::refresh(),
                    Some("check") => server::preflight(&s, &v),
                    Some("prepare") => runtime::prepare(&s, &v),
                    Some("quick") => (|| {
                        if !runtime::ready(&v) {
                            runtime::prepare(&s, &v)?;
                        }
                        s.check()?;
                        server::preflight(&s, &v)?;
                        s.check()?;
                        server::run(&s, &v, &q)
                    })(),
                    Some("backup") => server::backup(&s, &v),
                    _ => server::run(&s, &v, &q),
                };
                let _ = fs::remove_file("playing");
                let mut m = s.lock();
                m.friend.close();
                m.cmd = None;
                m.since = None;
                m.rss = 0;
                m.phase = "idle".into();
                m.msg = result.unwrap_or_else(|e| format!("{e:#}").chars().take(240).collect());
            });
        }
        _ => bail!("Неизвестная команда"),
    }
    Ok(json!({"ok":true}))
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--check-java") {
        let mut cmd = server::java(17).unwrap();
        std::process::exit(cmd.arg("-version").status()?.code().unwrap_or(1))
    }
    process::serve(|_| {
        let p = Port::default();
        p.lock().phase = "idle".into();
        p.update("Сервер остановлен");
        Ok(Box::new(p))
    })
    .await
}
