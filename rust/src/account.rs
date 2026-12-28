use crate::i18n::tr;
use crate::platform;
use eframe::egui::ColorImage;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    ptr::{null, null_mut},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        BCryptGenRandom, CryptProtectData, CryptUnprotectData, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};

pub const CALLBACK: &str = "http://127.0.0.1:48152/callback";
const SESSION_FILE: &str = "account-rust.bin";

#[derive(Deserialize)]
pub struct Profile {
    pub id: u64,
    pub username: String,
    avatar_url: String,
}

#[derive(Serialize, Deserialize)]
struct Credentials {
    client_id: u64,
    client_secret: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

pub struct SignedIn {
    pub profile: Profile,
    pub avatar: Option<ColorImage>,
    pub saved: bool,
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn protected(data: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(tr("Windows не удалось обработать данные авторизации").into());
        }
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}

fn save(root: &Path, credentials: &Credentials) -> Result<(), String> {
    let data = serde_json::to_vec(credentials).map_err(|_| tr("Ошибка сохранения аккаунта"))?;
    let encrypted = protected(&data, true)?;
    let temporary = root.join(format!("{SESSION_FILE}.{}.tmp", std::process::id()));
    fs::write(&temporary, encrypted).map_err(|_| tr("Не удалось сохранить аккаунт"))?;
    fs::rename(&temporary, root.join(SESSION_FILE))
        .map_err(|_| tr("Не удалось сохранить аккаунт").into())
}

pub fn has_session(root: &Path) -> bool {
    root.join(SESSION_FILE).is_file()
}

pub fn logout(root: &Path) -> Result<(), String> {
    if has_session(root) {
        fs::remove_file(root.join(SESSION_FILE))
            .map_err(|_| tr("Не удалось удалить сохранённый вход"))?;
    }
    Ok(())
}

fn request(args: &[&str], input: Option<&str>, max_size: &str) -> Result<Vec<u8>, String> {
    let mut child = Command::new("curl.exe")
        .creation_flags(0x08000000)
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--max-time",
            "25",
            "--max-filesize",
            max_size,
        ])
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| tr("Не удалось запустить сетевой запрос"))?;
    if let Some(input) = input {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(input.as_bytes())
                .map_err(|_| tr("Не удалось подготовить запрос"))?;
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|_| tr("Ошибка подключения к osu!"))?;
    if !output.status.success() {
        return Err(tr(
            "osu! отклонил запрос или недоступен. Проверьте подключение и настройки OAuth.",
        )
        .into());
    }
    Ok(output.stdout)
}

fn token(params: &[(&str, &str)]) -> Result<Token, String> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish();
    let bytes = request(
        &[
            "https://osu.ppy.sh/oauth/token",
            "--header",
            "Content-Type: application/x-www-form-urlencoded",
            "--data-binary",
            "@-",
        ],
        Some(&body),
        "1000000",
    )?;
    serde_json::from_slice(&bytes).map_err(|_| tr("Не удалось получить токен osu!").into())
}

fn profile(access_token: &str) -> Result<Profile, String> {
    if access_token.is_empty()
        || !access_token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
    {
        return Err(tr("Некорректный токен osu!").into());
    }
    let bytes = request(
        &["https://osu.ppy.sh/api/v2/me/osu", "--header", "@-"],
        Some(&format!(
            "Authorization: Bearer {access_token}\nAccept: application/json\n"
        )),
        "1000000",
    )?;
    serde_json::from_slice(&bytes).map_err(|_| tr("Не удалось получить профиль osu!").into())
}

fn avatar(profile: &Profile) -> Option<ColorImage> {
    let url = Url::parse(&profile.avatar_url).ok()?;
    if url.scheme() != "https" || !matches!(url.host_str(), Some("a.ppy.sh" | "osu.ppy.sh")) {
        return None;
    }
    let data = request(&[url.as_str()], None, "2000000").ok()?;
    let image = image::load_from_memory(&data)
        .ok()?
        .thumbnail(96, 96)
        .to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

fn finish(root: &Path, credentials: Credentials) -> Result<SignedIn, String> {
    let profile = profile(&credentials.access_token)?;
    let saved = save(root, &credentials).is_ok();
    let avatar = avatar(&profile);
    Ok(SignedIn {
        profile,
        avatar,
        saved,
    })
}

pub fn restore(root: &Path) -> Result<SignedIn, String> {
    let encrypted = fs::read(root.join(SESSION_FILE)).map_err(|_| tr("Нет сохранённого входа"))?;
    let mut credentials: Credentials = serde_json::from_slice(&protected(&encrypted, false)?)
        .map_err(|_| tr("Сохранённый вход повреждён"))?;
    if credentials.expires_at <= timestamp() + 60 {
        let next = token(&[
            ("client_id", &credentials.client_id.to_string()),
            ("client_secret", &credentials.client_secret),
            ("refresh_token", &credentials.refresh_token),
            ("grant_type", "refresh_token"),
        ])?;
        credentials.access_token = next.access_token;
        credentials.refresh_token = next.refresh_token;
        credentials.expires_at = timestamp() + next.expires_in;
        save(root, &credentials)?;
    }
    finish(root, credentials)
}

fn callback_code(request: &str, expected_state: &str) -> Option<Result<String, String>> {
    let mut parts = request.lines().next()?.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let target = parts.next()?;
    if !target.starts_with("/callback?") {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1:48152{target}")).ok()?;
    if url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .as_deref()
        != Some(expected_state)
    {
        return None;
    }
    Some(
        url.query_pairs()
            .find(|(k, _)| k == "code")
            .map(|(_, v)| v.into_owned())
            .filter(|code| !code.is_empty())
            .ok_or_else(|| tr("Вход в osu! отменён").into()),
    )
}

fn respond(stream: &mut TcpStream, accepted: bool) {
    let text = if accepted {
        tr("<h2>OsuGlass</h2><p>Вернитесь в приложение для завершения входа.</p>")
    } else {
        tr("<h2>OsuGlass</h2><p>Некорректный запрос.</p>")
    };
    let _ = write!(stream, "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", if accepted { "200 OK" } else { "400 Bad Request" }, text.len(), text);
}

pub fn login(root: &Path, client_id: u64, client_secret: &str) -> Result<SignedIn, String> {
    let listener = TcpListener::bind("127.0.0.1:48152")
        .map_err(|_| tr("Порт входа 48152 занят. Закройте другой экземпляр OsuGlass."))?;
    listener
        .set_nonblocking(true)
        .map_err(|_| tr("Не удалось подготовить вход"))?;
    let mut random = [0u8; 32];
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            random.as_mut_ptr(),
            random.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != 0
    {
        return Err(tr("Не удалось подготовить безопасный вход").into());
    }
    let state: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let mut authorize = Url::parse("https://osu.ppy.sh/oauth/authorize").unwrap();
    authorize
        .query_pairs_mut()
        .append_pair("client_id", &client_id.to_string())
        .append_pair("redirect_uri", CALLBACK)
        .append_pair("response_type", "code")
        .append_pair("scope", "identify public")
        .append_pair("state", &state);
    if !platform::open(authorize.as_str()) {
        return Err(tr("Не удалось открыть окно входа osu!").into());
    }
    let deadline = Instant::now() + Duration::from_secs(180);
    let code = loop {
        if Instant::now() >= deadline {
            return Err(tr("Время ожидания входа истекло. Повторите попытку.").into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut request = String::new();
                let read = BufReader::new((&mut stream).take(8192)).read_line(&mut request);
                let code = read.ok().and_then(|_| callback_code(&request, &state));
                respond(&mut stream, code.is_some());
                if let Some(result) = code {
                    break result?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(_) => return Err(tr("Ошибка локального входа").into()),
        }
    };
    let next = token(&[
        ("client_id", &client_id.to_string()),
        ("client_secret", client_secret),
        ("code", &code),
        ("grant_type", "authorization_code"),
        ("redirect_uri", CALLBACK),
    ])?;
    finish(
        root,
        Credentials {
            client_id,
            client_secret: client_secret.into(),
            access_token: next.access_token,
            refresh_token: next.refresh_token,
            expires_at: timestamp() + next.expires_in,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_callback_state() {
        assert_eq!(
            callback_code(
                "GET /callback?code=abc%2Bdef&state=nonce HTTP/1.1\r\n",
                "nonce"
            )
            .unwrap()
            .unwrap(),
            "abc+def"
        );
        assert!(callback_code("GET /callback?code=abc&state=wrong HTTP/1.1", "nonce").is_none());
        assert!(callback_code(
            "GET /callback?error=access_denied&state=nonce HTTP/1.1",
            "nonce"
        )
        .unwrap()
        .is_err());
    }
    #[test]
    fn protects_session_with_windows() {
        let plain = b"fake OAuth test token";
        let encrypted = protected(plain, true).unwrap();
        assert_ne!(encrypted, plain);
        assert_eq!(protected(&encrypted, false).unwrap(), plain);
    }
}
