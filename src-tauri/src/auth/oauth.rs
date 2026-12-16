//! Fluxo OAuth2 com PKCE (RFC 8252) para apps nativos, em duas variantes de
//! redirect: loopback no desktop e custom scheme no mobile.
//!
//! Desktop: gera `code_verifier`/`code_challenge`, sobe um listener TCP em
//! porta efêmera de 127.0.0.1, abre o navegador do sistema na tela de
//! consentimento e aguarda o redirect com o authorization code.
//!
//! Mobile: o redirect é um custom scheme registrado pelo app (ver
//! `OAuthConfig::mobile_redirect`), entregue de volta pelo SO como deep link.
//!
//! Nos dois casos o code é trocado por tokens direto no token endpoint do
//! provedor. Os clients são todos públicos: o que protege a troca é o PKCE
//! mais o `state`, não um segredo embutido no binário.

use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::Rng;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::error::{AppError, AppResult};

/// Caminho comum aos redirects mobile, logo após o custom scheme de cada
/// provedor. O intent-filter registrado em `tauri.conf.json` casa só pelo
/// scheme (o Android ignora filtro de path quando a URI não tem host), então
/// quem confere o caminho é o filtro do deep link em `commands.rs`.
const MOBILE_REDIRECT_PATH: &str = "/oauth2redirect";

const GOOGLE_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_ENDPOINT: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
/// `drive.file` (não-sensível): o app só enxerga arquivos criados por ele.
/// `openid email` permite exibir a conta conectada na UI.
const GOOGLE_SCOPE: &str = "openid email https://www.googleapis.com/auth/drive.file";

const DROPBOX_AUTH_ENDPOINT: &str = "https://www.dropbox.com/oauth2/authorize";
const DROPBOX_TOKEN_ENDPOINT: &str = "https://api.dropboxapi.com/oauth2/token";
const DROPBOX_REVOKE_ENDPOINT: &str = "https://api.dropboxapi.com/2/auth/token/revoke";
const REVOKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Apps com "Scoped access" no App Console do Dropbox exigem que o token
/// resultante carregue explicitamente cada escopo de conteúdo — omitir aqui
/// gera um token só de leitura de conta, sem acesso a arquivo nenhum. A
/// restrição à App Folder (equivalente ao `drive.file`) vem do tipo de
/// acesso do app no console, não de um escopo de path.
const DROPBOX_SCOPE: &str =
    "account_info.read files.metadata.read files.metadata.write files.content.read files.content.write";

const MICROSOFT_AUTH_ENDPOINT: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
const MICROSOFT_TOKEN_ENDPOINT: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
/// `Files.ReadWrite.AppFolder`: mesmo espírito do `drive.file` — o app só
/// enxerga sua própria pasta especial (`/me/drive/special/approot`).
const MICROSOFT_SCOPE: &str = "offline_access Files.ReadWrite.AppFolder User.Read";

const LOOPBACK_HOST: &str = "127.0.0.1";
const AUTH_FLOW_TIMEOUT: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

const SUCCESS_PAGE: &str = "<!doctype html><html lang=\"pt-BR\"><meta charset=\"utf-8\">\
<title>Slot2Sync</title><body style=\"font-family:sans-serif;text-align:center;padding-top:4rem\">\
<h2>Slot2Sync autorizado ✔</h2><p>Pode fechar esta aba e voltar ao aplicativo.</p></body></html>";

const ERROR_PAGE: &str = "<!doctype html><html lang=\"pt-BR\"><meta charset=\"utf-8\">\
<title>Slot2Sync</title><body style=\"font-family:sans-serif;text-align:center;padding-top:4rem\">\
<h2>Autorização não concluída ✘</h2><p>Volte ao Slot2Sync e tente novamente.</p></body></html>";

/// Estratégia de obtenção do e-mail do usuário conectado — cada provedor tem
/// um endpoint e um shape de resposta próprios; todas convergem para o mesmo
/// `Option<String>` que `AuthStatus.email` expõe.
#[derive(Clone, Copy)]
pub enum UserinfoStrategy {
    /// OIDC padrão: `GET {endpoint}` com Bearer, campo `email` no corpo.
    GoogleOidc,
    /// `POST https://api.dropboxapi.com/2/users/get_current_account` com
    /// Bearer, campo `email` aninhado em `{ "email": "..." }` no corpo (a API
    /// do Dropbox devolve um objeto de conta, não um JWT/OIDC claims).
    DropboxAccount,
    /// Microsoft Graph `GET https://graph.microsoft.com/v1.0/me` com Bearer;
    /// `mail` costuma vir preenchido, com `userPrincipalName` como fallback
    /// (contas pessoais às vezes não têm `mail` setado).
    MicrosoftGraph,
}

/// Lê uma credencial embutida em build-time (`option_env!`, ver `build.rs`),
/// com fallback para o ambiente de runtime. `option_env!` só enxerga literal,
/// então cada chave precisa da sua própria expansão.
macro_rules! embedded_env {
    ($key:literal) => {
        option_env!($key)
            .map(str::to_owned)
            // Release builds only trust what was embedded.
            .or_else(|| {
                cfg!(debug_assertions)
                    .then(|| std::env::var($key).ok())
                    .flatten()
            })
    };
}

#[derive(Clone)]
pub struct OAuthConfig {
    pub client_id: String,
    pub auth_endpoint: String,
    pub token_endpoint: String,
    pub scope: String,
    pub userinfo: UserinfoStrategy,
    /// Secret do client, exigido só pelo Google: o token endpoint recusa a
    /// troca do authorization code sem ele, mesmo com PKCE. Num client
    /// instalado ele não é confidencial — RFC 8252 e a própria doc do Google
    /// partem do princípio de que apps distribuídos a dispositivos não
    /// guardam segredo. Dropbox e Microsoft aceitam PKCE puro e ficam `None`.
    pub client_secret: Option<String>,
    /// Redirect URI do fluxo mobile: um custom scheme que o app registra e o
    /// SO devolve como deep link. `None` no desktop, onde o redirect é o
    /// loopback em `127.0.0.1` (ver `authorize_interactive`).
    pub mobile_redirect: Option<String>,
    /// Endpoint that revokes only this device's sign-in. `None` for Google,
    /// whose revocation drops the grant of every device, and for Microsoft,
    /// which has none.
    pub revoke_endpoint: Option<String>,
    /// Parâmetros extra da URL de autorização que pedem um refresh token —
    /// cada provedor tem sua própria convenção (Google: `access_type=offline`
    /// e `prompt=consent`; Dropbox: `token_access_type=offline`; Microsoft já
    /// cobre isso via o escopo `offline_access`, sem parâmetro extra).
    pub extra_auth_params: &'static [(&'static str, &'static str)],
}

impl OAuthConfig {
    /// Monta a config do provedor a partir das variáveis `SLOT2SYNC_*`.
    /// Devolve `None` quando o client ID daquele provedor não foi embutido —
    /// o provedor apenas some da UI, sem derrubar o app.
    pub fn from_env(provider: crate::remote::ProviderKind) -> Option<Self> {
        use crate::remote::ProviderKind;
        match provider {
            ProviderKind::GoogleDrive => Self::google(),
            ProviderKind::Dropbox => Self::dropbox(),
            ProviderKind::OneDrive => Self::onedrive(),
            // Pasta local/rede não usa OAuth — nunca deveria chegar aqui.
            ProviderKind::LocalFolder => None,
        }
    }

    /// Google usa um client por plataforma: no mobile o tipo Android/iOS, sem
    /// secret e com redirect no client ID invertido; no desktop o tipo
    /// "Aplicativo para computador", com loopback e secret não confidencial.
    fn google() -> Option<Self> {
        let (client_id, client_secret, mobile_redirect) = if cfg!(mobile) {
            let id = embedded_env!("SLOT2SYNC_GOOGLE_MOBILE_CLIENT_ID")?;
            let redirect = google_reverse_redirect(&id);
            (id, None, Some(redirect))
        } else {
            (
                embedded_env!("SLOT2SYNC_GOOGLE_CLIENT_ID")?,
                embedded_env!("SLOT2SYNC_GOOGLE_CLIENT_SECRET"),
                None,
            )
        };
        Some(Self {
            client_id,
            auth_endpoint: GOOGLE_AUTH_ENDPOINT.to_string(),
            token_endpoint: GOOGLE_TOKEN_ENDPOINT.to_string(),
            scope: GOOGLE_SCOPE.to_string(),
            userinfo: UserinfoStrategy::GoogleOidc,
            client_secret,
            mobile_redirect,
            revoke_endpoint: None,
            extra_auth_params: &[("access_type", "offline"), ("prompt", "consent")],
        })
    }

    /// Dropbox usa o mesmo client (app key) nas duas plataformas. O redirect
    /// mobile default segue a convenção `db-<app key>://`, mas continua
    /// sobrescrevível: o console exige que a URI esteja registrada lá, e
    /// quem registra escolhe o formato.
    fn dropbox() -> Option<Self> {
        let client_id = embedded_env!("SLOT2SYNC_DROPBOX_CLIENT_ID")?;
        let mobile_redirect = embedded_env!("SLOT2SYNC_DROPBOX_MOBILE_REDIRECT")
            .or_else(|| Some(format!("db-{client_id}:/{MOBILE_REDIRECT_PATH}")));
        Some(Self {
            client_id,
            auth_endpoint: DROPBOX_AUTH_ENDPOINT.to_string(),
            token_endpoint: DROPBOX_TOKEN_ENDPOINT.to_string(),
            scope: DROPBOX_SCOPE.to_string(),
            userinfo: UserinfoStrategy::DropboxAccount,
            client_secret: None,
            mobile_redirect,
            revoke_endpoint: Some(DROPBOX_REVOKE_ENDPOINT.to_string()),
            extra_auth_params: &[("token_access_type", "offline")],
        })
    }

    /// Microsoft usa o mesmo client público nas duas plataformas. O redirect
    /// mobile (`msauth://<package>/<hash da assinatura>`) embute o hash do
    /// keystore, que não é derivável daqui: vem da env var, e sem ela o
    /// login mobile falha com mensagem explícita (ver `require_mobile_redirect`).
    fn onedrive() -> Option<Self> {
        Some(Self {
            client_id: embedded_env!("SLOT2SYNC_ONEDRIVE_CLIENT_ID")?,
            auth_endpoint: MICROSOFT_AUTH_ENDPOINT.to_string(),
            token_endpoint: MICROSOFT_TOKEN_ENDPOINT.to_string(),
            scope: MICROSOFT_SCOPE.to_string(),
            userinfo: UserinfoStrategy::MicrosoftGraph,
            client_secret: None,
            mobile_redirect: embedded_env!("SLOT2SYNC_ONEDRIVE_MOBILE_REDIRECT"),
            revoke_endpoint: None,
            extra_auth_params: &[],
        })
    }

    /// Redirect mobile do provedor, ou erro explicando qual credencial falta.
    /// O comando Tauri usa isto para filtrar o deep link que chega.
    pub fn require_mobile_redirect(&self) -> AppResult<&str> {
        self.mobile_redirect.as_deref().ok_or_else(|| {
            AppError::Auth(
                "redirect mobile não configurado para este provedor (veja .env.example)".into(),
            )
        })
    }
}

/// The scheme must also be registered in the deep-link config, which the
/// Android build receives through `--config` (see `.env.example`).
fn google_reverse_redirect(client_id: &str) -> String {
    let scheme = super::google_scheme::google_mobile_scheme(client_id);
    format!("{scheme}:{MOBILE_REDIRECT_PATH}")
}

#[derive(Debug, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub expires_in: u64,
    #[serde(default)]
    pub refresh_token: Option<String>,
}

struct Pkce {
    verifier: String,
    challenge: String,
}

fn generate_pkce() -> Pkce {
    let mut bytes = [0u8; 64];
    rand::rng().fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let challenge = challenge_for(&verifier);
    Pkce {
        verifier,
        challenge,
    }
}

fn challenge_for(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn random_state() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Executa o fluxo interativo completo e retorna os tokens.
pub async fn authorize_interactive(
    http: &reqwest::Client,
    config: &OAuthConfig,
) -> AppResult<TokenResponse> {
    let pkce = generate_pkce();
    let state = random_state();

    let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://{LOOPBACK_HOST}:{port}");

    let auth_url = build_auth_url(config, &redirect_uri, &pkce.challenge, &state)?;

    open::that_detached(auth_url.as_str())
        .map_err(|e| AppError::Auth(format!("não foi possível abrir o navegador: {e}")))?;
    tracing::info!("waiting for authorization in the browser");
    tracing::debug!(port, "loopback listening");

    let code = tokio::time::timeout(AUTH_FLOW_TIMEOUT, wait_for_code(&listener, &state))
        .await
        .map_err(|_| {
            AppError::Auth("tempo esgotado aguardando a autorização no navegador".into())
        })??;

    exchange_code(http, config, &code, &pkce.verifier, &redirect_uri).await
}

/// Fluxo OAuth mobile: abre o browser com o custom scheme do app como redirect.
/// O provedor devolve o code direto ao app, que o SO entrega como deep link e o
/// chamador repassa pelo `redirect_rx` (o listener é montado antes de abrir o
/// browser, para não perder o redirect se o app já estiver em background).
#[cfg(mobile)]
pub async fn authorize_interactive_mobile<R: tauri::Runtime>(
    http: &reqwest::Client,
    config: &OAuthConfig,
    app: &tauri::AppHandle<R>,
    mut redirect_rx: tokio::sync::mpsc::Receiver<String>,
) -> AppResult<TokenResponse> {
    use tauri_plugin_opener::OpenerExt;

    let redirect_uri = config.require_mobile_redirect()?.to_string();

    let pkce = generate_pkce();
    let state = random_state();

    let auth_url = build_auth_url(config, &redirect_uri, &pkce.challenge, &state)?;

    app.opener()
        .open_url(auth_url.as_str(), None::<&str>)
        .map_err(|e| AppError::Auth(format!("não foi possível abrir o navegador: {e}")))?;
    tracing::info!("aguardando autorização via deep link (redirect: {redirect_uri})");

    let code = tokio::time::timeout(
        AUTH_FLOW_TIMEOUT,
        wait_for_redirect(&mut redirect_rx, &state),
    )
    .await
    .map_err(|_| AppError::Auth("timed out waiting for the OAuth deep link".into()))??;

    exchange_code(http, config, &code, &pkce.verifier, &redirect_uri).await
}

/// Any app can open our scheme, so a redirect that does not carry this
/// login's `state` is ignored instead of ending the login.
#[cfg(any(mobile, test))]
async fn wait_for_redirect(
    redirects: &mut tokio::sync::mpsc::Receiver<String>,
    expected_state: &str,
) -> AppResult<String> {
    while let Some(redirect) = redirects.recv().await {
        let Ok(url) = url::Url::parse(&redirect) else {
            continue;
        };
        let param = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        if param("state").as_deref() != Some(expected_state) {
            tracing::warn!("ignoring an OAuth redirect from another login");
            continue;
        }
        if let Some(error) = param("error") {
            return Err(AppError::Auth(format!(
                "the provider refused the authorization: {error}"
            )));
        }
        return param("code")
            .ok_or_else(|| AppError::Auth("deep link without an authorization code".into()));
    }
    Err(AppError::Auth(
        "the deep link channel closed before the redirect".into(),
    ))
}

pub async fn revoke_token(
    http: &reqwest::Client,
    endpoint: &str,
    access_token: &str,
) -> AppResult<()> {
    http.post(endpoint)
        .bearer_auth(access_token)
        .timeout(REVOKE_TIMEOUT)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

/// Monta a URL de consentimento OAuth2+PKCE, com os parâmetros extras de cada
/// provedor (ver `OAuthConfig::extra_auth_params`). Compartilhada pelas
/// variantes desktop e mobile de `authorize_interactive*` — só a origem do
/// `redirect_uri` (loopback local vs. custom scheme) muda entre elas.
fn build_auth_url(
    config: &OAuthConfig,
    redirect_uri: &str,
    challenge: &str,
    state: &str,
) -> AppResult<url::Url> {
    let mut auth_url = url::Url::parse(&config.auth_endpoint)
        .map_err(|e| AppError::Auth(format!("URL de autorização inválida: {e}")))?;
    {
        let mut query = auth_url.query_pairs_mut();
        query
            .append_pair("client_id", &config.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", &config.scope)
            .append_pair("code_challenge", challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", state);
        for (key, value) in config.extra_auth_params {
            query.append_pair(key, value);
        }
    }
    Ok(auth_url)
}

/// Aceita conexões no listener até receber o redirect do OAuth (ignorando
/// requisições alheias, ex.: favicon), valida o `state` e devolve o code.
async fn wait_for_code(listener: &TcpListener, expected_state: &str) -> AppResult<String> {
    let mut reading = tokio::task::JoinSet::new();
    loop {
        let (mut stream, target) = tokio::select! {
            accepted = listener.accept() => {
                let (mut stream, _) = accepted?;
                reading.spawn(async move {
                    let read = read_request_target(&mut stream);
                    let target = tokio::time::timeout(REQUEST_TIMEOUT, read).await;
                    (stream, target.ok().and_then(Result::ok))
                });
                continue;
            }
            Some(Ok((stream, Some(target)))) = reading.join_next() => (stream, target),
        };

        let Some(params) = parse_redirect_target(&target) else {
            respond(&mut stream, "404 Not Found", "").await;
            continue;
        };

        // Any local program can reach the port: only this login's state ends it.
        if params.state.as_deref() != Some(expected_state) {
            respond(&mut stream, "400 Bad Request", ERROR_PAGE).await;
            tracing::warn!("ignoring an OAuth redirect from another login");
            continue;
        }
        if let Some(error) = params.error {
            respond(&mut stream, "200 OK", ERROR_PAGE).await;
            return Err(AppError::Auth(format!(
                "the provider refused the authorization: {error}"
            )));
        }
        match params.code {
            Some(code) => {
                respond(&mut stream, "200 OK", SUCCESS_PAGE).await;
                return Ok(code);
            }
            None => {
                respond(&mut stream, "400 Bad Request", ERROR_PAGE).await;
                return Err(AppError::Auth(
                    "redirect recebido sem authorization code".into(),
                ));
            }
        }
    }
}

async fn read_request_target(stream: &mut TcpStream) -> AppResult<String> {
    let mut buf = vec![0u8; 8192];
    let mut len = 0;
    while len < buf.len() {
        let n = stream.read(&mut buf[len..]).await?;
        len += n;
        if n == 0 || buf[..len].windows(4).any(|end| end == b"\r\n\r\n") {
            break;
        }
    }
    let request = String::from_utf8_lossy(&buf[..len]);
    let first_line = request.lines().next().unwrap_or_default();
    Ok(first_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string())
}

#[derive(Debug, Default, PartialEq)]
struct RedirectParams {
    code: Option<String>,
    error: Option<String>,
    state: Option<String>,
}

/// `None` quando a requisição não é o redirect do OAuth (sem `code`/`error`).
fn parse_redirect_target(target: &str) -> Option<RedirectParams> {
    let url = url::Url::parse(&format!("http://localhost{target}")).ok()?;
    let mut params = RedirectParams::default();
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => params.code = Some(value.into_owned()),
            "error" => params.error = Some(value.into_owned()),
            "state" => params.state = Some(value.into_owned()),
            _ => {}
        }
    }
    if params.code.is_some() || params.error.is_some() {
        Some(params)
    } else {
        None
    }
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn exchange_code(
    http: &reqwest::Client,
    config: &OAuthConfig,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> AppResult<TokenResponse> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("code_verifier", verifier),
        ("client_id", config.client_id.as_str()),
        ("redirect_uri", redirect_uri),
    ];
    if let Some(secret) = config.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    post_token_at(http, &config.token_endpoint, &form).await
}

pub async fn refresh_access_token(
    http: &reqwest::Client,
    config: &OAuthConfig,
    refresh_token: &str,
) -> AppResult<TokenResponse> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", config.client_id.as_str()),
    ];
    if let Some(secret) = config.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    match request_token(http, &config.token_endpoint, &form).await? {
        Ok(tokens) => Ok(tokens),
        Err((status, body)) if rejects_credentials(status, &body) => Err(AppError::ReauthRequired(
            format!("token endpoint returned {status}: {body}"),
        )),
        Err((status, body)) => Err(token_endpoint_error(status, &body)),
    }
}

fn rejects_credentials(status: reqwest::StatusCode, body: &str) -> bool {
    #[derive(Deserialize)]
    struct TokenError {
        error: String,
    }
    status == reqwest::StatusCode::UNAUTHORIZED
        || serde_json::from_str::<TokenError>(body).is_ok_and(|e| {
            matches!(
                e.error.as_str(),
                "invalid_grant" | "invalid_client" | "unauthorized_client"
            )
        })
}

fn token_endpoint_error(status: reqwest::StatusCode, body: &str) -> AppError {
    AppError::Auth(format!("token endpoint retornou {status}: {body}"))
}

/// The inner `Err` is a non-success HTTP answer, left for the caller to classify.
async fn request_token(
    http: &reqwest::Client,
    endpoint: &str,
    form: &[(&str, &str)],
) -> AppResult<Result<TokenResponse, (reqwest::StatusCode, String)>> {
    let response = http.post(endpoint).form(form).send().await?;
    if !response.status().is_success() {
        let status = response.status();
        return Ok(Err((status, response.text().await.unwrap_or_default())));
    }
    Ok(Ok(response.json::<TokenResponse>().await?))
}

async fn post_token_at(
    http: &reqwest::Client,
    endpoint: &str,
    form: &[(&str, &str)],
) -> AppResult<TokenResponse> {
    request_token(http, endpoint, form)
        .await?
        .map_err(|(status, body)| token_endpoint_error(status, &body))
}

const DROPBOX_ACCOUNT_ENDPOINT: &str = "https://api.dropboxapi.com/2/users/get_current_account";
const MICROSOFT_ME_ENDPOINT: &str = "https://graph.microsoft.com/v1.0/me";

#[derive(Debug, Deserialize)]
struct UserInfo {
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphUser {
    mail: Option<String>,
    #[serde(rename = "userPrincipalName")]
    user_principal_name: Option<String>,
}

/// Best-effort: falha em obter o e-mail não impede a conexão. Endpoint
/// injetável para os chamadores poderem testar contra um servidor fake.
/// Usado por `GoogleOidc` (GET simples, campo `email` no corpo).
pub(super) async fn fetch_user_email_at(
    http: &reqwest::Client,
    endpoint: &str,
    access_token: &str,
) -> AppResult<Option<String>> {
    let response = http.get(endpoint).bearer_auth(access_token).send().await?;
    if !response.status().is_success() {
        return Ok(None);
    }
    Ok(response
        .json::<UserInfo>()
        .await
        .map(|u| u.email)
        .unwrap_or(None))
}

/// `POST` com corpo vazio — a API do Dropbox devolve o mesmo shape `{email}`
/// dentre outros campos, então reaproveita `UserInfo`.
async fn fetch_dropbox_email_at(
    http: &reqwest::Client,
    endpoint: &str,
    access_token: &str,
) -> AppResult<Option<String>> {
    let response = http
        .post(endpoint)
        .bearer_auth(access_token)
        .json(&serde_json::json!({}))
        .send()
        .await?;
    if !response.status().is_success() {
        return Ok(None);
    }
    Ok(response
        .json::<UserInfo>()
        .await
        .map(|u| u.email)
        .unwrap_or(None))
}

/// `mail` costuma vir preenchido; contas pessoais às vezes só têm
/// `userPrincipalName` (que também é um e-mail válido nesse caso).
async fn fetch_microsoft_email_at(
    http: &reqwest::Client,
    endpoint: &str,
    access_token: &str,
) -> AppResult<Option<String>> {
    let response = http.get(endpoint).bearer_auth(access_token).send().await?;
    if !response.status().is_success() {
        return Ok(None);
    }
    Ok(response
        .json::<GraphUser>()
        .await
        .ok()
        .and_then(|u| u.mail.or(u.user_principal_name)))
}

/// Despacha para o endpoint/shape certo conforme a estratégia do provedor.
pub(super) async fn fetch_user_email(
    strategy: UserinfoStrategy,
    http: &reqwest::Client,
    access_token: &str,
) -> Option<String> {
    let result = match strategy {
        UserinfoStrategy::GoogleOidc => {
            fetch_user_email_at(http, GOOGLE_USERINFO_ENDPOINT, access_token).await
        }
        UserinfoStrategy::DropboxAccount => {
            fetch_dropbox_email_at(http, DROPBOX_ACCOUNT_ENDPOINT, access_token).await
        }
        UserinfoStrategy::MicrosoftGraph => {
            fetch_microsoft_email_at(http, MICROSOFT_ME_ENDPOINT, access_token).await
        }
    };
    result.unwrap_or(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_challenge_segue_rfc_7636() {
        // Vetor de teste do apêndice B da RFC 7636.
        assert_eq!(
            challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn verifier_tem_tamanho_valido() {
        let pkce = generate_pkce();
        // RFC 7636 exige entre 43 e 128 caracteres.
        assert!((43..=128).contains(&pkce.verifier.len()));
        assert_eq!(challenge_for(&pkce.verifier), pkce.challenge);
    }

    #[test]
    fn parse_extrai_code_e_state_do_redirect() {
        let params = parse_redirect_target("/?state=xyz&code=4%2F0Abc-_123").unwrap();
        assert_eq!(params.code.as_deref(), Some("4/0Abc-_123"));
        assert_eq!(params.state.as_deref(), Some("xyz"));
        assert_eq!(params.error, None);
    }

    #[test]
    fn parse_extrai_erro_de_acesso_negado() {
        let params = parse_redirect_target("/?error=access_denied&state=xyz").unwrap();
        assert_eq!(params.error.as_deref(), Some("access_denied"));
        assert_eq!(params.code, None);
    }

    #[test]
    fn parse_ignora_requisicoes_alheias() {
        assert_eq!(parse_redirect_target("/favicon.ico"), None);
        assert_eq!(parse_redirect_target("/"), None);
        assert_eq!(parse_redirect_target("/?foo=bar"), None);
    }

    #[test]
    fn build_auth_url_inclui_pkce_state_e_parametros_extras() {
        let config = OAuthConfig {
            client_id: "client-teste".into(),
            auth_endpoint: DROPBOX_AUTH_ENDPOINT.to_string(),
            token_endpoint: DROPBOX_TOKEN_ENDPOINT.to_string(),
            scope: DROPBOX_SCOPE.to_string(),
            userinfo: UserinfoStrategy::DropboxAccount,
            client_secret: None,
            mobile_redirect: None,
            revoke_endpoint: None,
            extra_auth_params: &[("token_access_type", "offline")],
        };
        let url = build_auth_url(
            &config,
            "http://127.0.0.1:9999",
            "challenge-xyz",
            "state-abc",
        )
        .unwrap();

        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs.get("client_id").unwrap(), "client-teste");
        assert_eq!(pairs.get("redirect_uri").unwrap(), "http://127.0.0.1:9999");
        assert_eq!(pairs.get("response_type").unwrap(), "code");
        assert_eq!(pairs.get("scope").unwrap(), DROPBOX_SCOPE);
        assert_eq!(pairs.get("code_challenge").unwrap(), "challenge-xyz");
        assert_eq!(pairs.get("code_challenge_method").unwrap(), "S256");
        assert_eq!(pairs.get("state").unwrap(), "state-abc");
        assert_eq!(pairs.get("token_access_type").unwrap(), "offline");
    }

    #[test]
    fn build_auth_url_rejeita_endpoint_invalido() {
        let config = OAuthConfig {
            client_id: "x".into(),
            auth_endpoint: "://endpoint-invalido".into(),
            token_endpoint: "://endpoint-invalido".into(),
            scope: "x".into(),
            userinfo: UserinfoStrategy::GoogleOidc,
            client_secret: None,
            mobile_redirect: None,
            revoke_endpoint: None,
            extra_auth_params: &[],
        };
        let err = build_auth_url(&config, "http://127.0.0.1:1", "c", "s").unwrap_err();
        assert!(matches!(err, AppError::Auth(msg) if msg.contains("URL de autorização inválida")));
    }

    #[test]
    fn random_state_gera_valores_unicos_com_tamanho_esperado() {
        let a = random_state();
        let b = random_state();
        assert_ne!(a, b);
        // 32 bytes em base64url sem padding = 43 caracteres.
        assert_eq!(a.len(), 43);
    }

    /// `option_env!` embute em build-time (via `.env`, ver `build.rs`) e vem
    /// ANTES do `.or_else(std::env::var)` em `from_env`. Num ambiente sem
    /// `.env` (a CI), estes testes exercitam o fallback de runtime, que é o
    /// que pretendem cobrir. Já numa máquina de desenvolvimento com o `.env`
    /// preenchido, o valor embutido vence tanto o `remove_var` quanto o
    /// `set_var`: nem a ausência de config nem o valor de teste são
    /// observáveis, e o teste não tem o que asseverar. Por isso cada um começa
    /// checando o `option_env!` do próprio provedor e desiste quando há
    /// credencial embutida — sem isso a suíte quebraria exatamente para quem
    /// roda o app localmente.
    ///
    /// Cada teste só toca as env vars do seu próprio provedor; os nomes não se
    /// sobrepõem entre testes, então rodar em paralelo é seguro.
    #[test]
    fn from_env_google_le_client_id_e_secret_da_env_var_de_runtime() {
        use crate::remote::ProviderKind;

        // Credencial embutida no binário: ver o comentário do bloco.
        if option_env!("SLOT2SYNC_GOOGLE_CLIENT_ID").is_some() {
            return;
        }

        std::env::remove_var("SLOT2SYNC_GOOGLE_CLIENT_ID");
        std::env::remove_var("SLOT2SYNC_GOOGLE_CLIENT_SECRET");
        assert!(OAuthConfig::from_env(ProviderKind::GoogleDrive).is_none());

        std::env::set_var("SLOT2SYNC_GOOGLE_CLIENT_ID", "google-client-teste");
        std::env::set_var("SLOT2SYNC_GOOGLE_CLIENT_SECRET", "client-secret-desktop");
        let config = OAuthConfig::from_env(ProviderKind::GoogleDrive).unwrap();
        assert_eq!(config.client_id, "google-client-teste");
        assert_eq!(config.auth_endpoint, GOOGLE_AUTH_ENDPOINT);
        assert_eq!(config.token_endpoint, GOOGLE_TOKEN_ENDPOINT);
        assert_eq!(config.scope, GOOGLE_SCOPE);
        assert!(matches!(config.userinfo, UserinfoStrategy::GoogleOidc));
        // O client Desktop do Google exige secret na troca do code; o mobile
        // usa o client Android/iOS e nunca chega aqui.
        assert_eq!(
            config.client_secret.as_deref(),
            Some("client-secret-desktop")
        );
        assert!(config.mobile_redirect.is_none());
        assert_eq!(
            config.extra_auth_params,
            &[("access_type", "offline"), ("prompt", "consent")]
        );

        std::env::remove_var("SLOT2SYNC_GOOGLE_CLIENT_ID");
        std::env::remove_var("SLOT2SYNC_GOOGLE_CLIENT_SECRET");
    }

    #[test]
    fn from_env_dropbox_usa_env_var_de_runtime_como_fallback() {
        use crate::remote::ProviderKind;

        // Credencial embutida no binário: ver o comentário do bloco.
        if option_env!("SLOT2SYNC_DROPBOX_CLIENT_ID").is_some() {
            return;
        }

        std::env::remove_var("SLOT2SYNC_DROPBOX_CLIENT_ID");
        std::env::remove_var("SLOT2SYNC_DROPBOX_MOBILE_REDIRECT");
        assert!(OAuthConfig::from_env(ProviderKind::Dropbox).is_none());

        std::env::set_var("SLOT2SYNC_DROPBOX_CLIENT_ID", "dropbox-client-teste");
        let config = OAuthConfig::from_env(ProviderKind::Dropbox).unwrap();
        assert_eq!(config.client_id, "dropbox-client-teste");
        assert_eq!(config.token_endpoint, DROPBOX_TOKEN_ENDPOINT);
        assert_eq!(config.scope, DROPBOX_SCOPE);
        assert!(matches!(config.userinfo, UserinfoStrategy::DropboxAccount));
        // Client público: PKCE puro, sem secret.
        assert!(config.client_secret.is_none());
        // Sem override, o redirect mobile sai da convenção `db-<app key>://`.
        assert_eq!(
            config.mobile_redirect.as_deref(),
            Some("db-dropbox-client-teste://oauth2redirect")
        );

        std::env::set_var(
            "SLOT2SYNC_DROPBOX_MOBILE_REDIRECT",
            "db-outro://oauth2redirect",
        );
        let config = OAuthConfig::from_env(ProviderKind::Dropbox).unwrap();
        assert_eq!(
            config.mobile_redirect.as_deref(),
            Some("db-outro://oauth2redirect")
        );

        std::env::remove_var("SLOT2SYNC_DROPBOX_CLIENT_ID");
        std::env::remove_var("SLOT2SYNC_DROPBOX_MOBILE_REDIRECT");
    }

    #[test]
    fn from_env_onedrive_usa_env_var_de_runtime_como_fallback() {
        use crate::remote::ProviderKind;

        // Credencial embutida no binário: ver o comentário do bloco.
        if option_env!("SLOT2SYNC_ONEDRIVE_CLIENT_ID").is_some() {
            return;
        }

        std::env::remove_var("SLOT2SYNC_ONEDRIVE_CLIENT_ID");
        assert!(OAuthConfig::from_env(ProviderKind::OneDrive).is_none());

        std::env::set_var("SLOT2SYNC_ONEDRIVE_CLIENT_ID", "onedrive-client-teste");
        let config = OAuthConfig::from_env(ProviderKind::OneDrive).unwrap();
        assert_eq!(config.client_id, "onedrive-client-teste");
        assert_eq!(config.token_endpoint, MICROSOFT_TOKEN_ENDPOINT);
        assert_eq!(config.scope, MICROSOFT_SCOPE);
        assert!(matches!(config.userinfo, UserinfoStrategy::MicrosoftGraph));
        assert!(config.extra_auth_params.is_empty());
        assert!(config.client_secret.is_none());
        // O redirect da Microsoft embute o hash da assinatura do APK, que não
        // é derivável do client ID: sem a env var, fica `None`.
        assert!(config.mobile_redirect.is_none());

        std::env::set_var(
            "SLOT2SYNC_ONEDRIVE_MOBILE_REDIRECT",
            "msauth://com.slot2sync.app/hash",
        );
        let config = OAuthConfig::from_env(ProviderKind::OneDrive).unwrap();
        assert_eq!(
            config.mobile_redirect.as_deref(),
            Some("msauth://com.slot2sync.app/hash")
        );

        std::env::remove_var("SLOT2SYNC_ONEDRIVE_MOBILE_REDIRECT");
        std::env::remove_var("SLOT2SYNC_ONEDRIVE_CLIENT_ID");
    }

    #[test]
    fn google_reverse_redirect_inverte_o_client_id() {
        assert_eq!(
            google_reverse_redirect("123456-abcdef.apps.googleusercontent.com"),
            "com.googleusercontent.apps.123456-abcdef:/oauth2redirect"
        );
    }

    /// Client ID sem o sufixo canônico (colado errado no `.env`, por exemplo)
    /// não vira um redirect malformado com o sufixo no meio: o valor é usado
    /// como está, e o erro aparece como redirect recusado pelo Google.
    #[test]
    fn google_reverse_redirect_tolera_client_id_sem_sufixo() {
        assert_eq!(
            google_reverse_redirect("123456-abcdef"),
            "com.googleusercontent.apps.123456-abcdef:/oauth2redirect"
        );
    }

    #[test]
    fn require_mobile_redirect_falha_quando_nao_configurado() {
        let config = OAuthConfig {
            client_id: "x".into(),
            auth_endpoint: MICROSOFT_AUTH_ENDPOINT.to_string(),
            token_endpoint: MICROSOFT_TOKEN_ENDPOINT.to_string(),
            scope: MICROSOFT_SCOPE.to_string(),
            userinfo: UserinfoStrategy::MicrosoftGraph,
            client_secret: None,
            mobile_redirect: None,
            revoke_endpoint: None,
            extra_auth_params: &[],
        };
        let err = config.require_mobile_redirect().unwrap_err();
        assert!(matches!(err, AppError::Auth(msg) if msg.contains("redirect mobile")));
    }

    #[test]
    fn from_env_local_folder_e_sempre_none() {
        use crate::remote::ProviderKind;

        // Não usa OAuth — nenhuma env var faz diferença.
        assert!(OAuthConfig::from_env(ProviderKind::LocalFolder).is_none());
    }

    #[tokio::test]
    async fn read_request_target_extrai_linha_de_requisicao() {
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let client = tokio::spawn(async move {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream
                .write_all(b"GET /callback?code=abc HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
        });

        let (mut stream, _) = listener.accept().await.unwrap();
        let target = read_request_target(&mut stream).await.unwrap();
        assert_eq!(target, "/callback?code=abc");
        client.await.unwrap();
    }

    #[tokio::test]
    async fn respond_escreve_status_e_corpo_http() {
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let reader = tokio::spawn(async move {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await.unwrap();
            String::from_utf8(buf).unwrap()
        });

        let (mut stream, _) = listener.accept().await.unwrap();
        respond(&mut stream, "200 OK", SUCCESS_PAGE).await;

        let response = reader.await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.contains(&format!("Content-Length: {}", SUCCESS_PAGE.len())));
        assert!(response.ends_with(SUCCESS_PAGE));
    }

    /// Simula um cliente HTTP simples que faz uma requisição GET de redirect
    /// contra o listener loopback do `wait_for_code`.
    async fn send_redirect(addr: std::net::SocketAddr, query: &str) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(format!("GET /?{query} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[tokio::test]
    async fn wait_for_code_ignora_requisicoes_alheias_e_aceita_o_redirect_correto() {
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let waiter = tokio::spawn(async move { wait_for_code(&listener, "state-ok").await });

        // Requisição irrelevante (ex.: favicon) deve ser ignorada, não encerrar o loop.
        let favicon_resp = send_redirect(addr, "").await;
        assert!(favicon_resp.starts_with("HTTP/1.1 404 Not Found"));

        // Agora o redirect de verdade.
        let ok_resp = send_redirect(addr, "state=state-ok&code=abc123").await;
        assert!(ok_resp.starts_with("HTTP/1.1 200 OK"));

        let code = waiter.await.unwrap().unwrap();
        assert_eq!(code, "abc123");
    }

    #[tokio::test]
    async fn requests_with_another_state_do_not_end_the_login() {
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let waiter = tokio::spawn(async move { wait_for_code(&listener, "expected").await });

        for forged in ["state=other&code=x", "error=access_denied"] {
            let response = send_redirect(addr, forged).await;
            assert!(response.starts_with("HTTP/1.1 400 Bad Request"), "{forged}");
        }
        send_redirect(addr, "state=expected&code=real").await;

        assert_eq!(waiter.await.unwrap().unwrap(), "real");
    }

    #[tokio::test]
    async fn a_silent_connection_does_not_block_the_redirect() {
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let waiter = tokio::spawn(async move { wait_for_code(&listener, "expected").await });

        let _silent = TcpStream::connect(addr).await.unwrap();
        let redirect = send_redirect(addr, "state=expected&code=real");
        tokio::time::timeout(Duration::from_secs(3), redirect)
            .await
            .expect("the silent connection blocked the loopback");

        assert_eq!(waiter.await.unwrap().unwrap(), "real");
    }

    #[tokio::test]
    async fn a_request_split_in_two_packets_is_read_whole() {
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let waiter = tokio::spawn(async move { wait_for_code(&listener, "expected").await });

        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(b"GET /?state=expected&co").await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        stream.write_all(b"de=real HTTP/1.1\r\n\r\n").await.unwrap();

        assert_eq!(waiter.await.unwrap().unwrap(), "real");
    }

    #[tokio::test]
    async fn wait_for_code_propaga_erro_de_autorizacao_negada() {
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let waiter = tokio::spawn(async move { wait_for_code(&listener, "state-ok").await });

        let resp = send_redirect(addr, "state=state-ok&error=access_denied").await;
        assert!(resp.starts_with("HTTP/1.1 200 OK"));

        let err = waiter.await.unwrap().unwrap_err();
        assert!(matches!(err, AppError::Auth(msg) if msg.contains("access_denied")));
    }

    // Não há teste para o branch `params.code == None` de `wait_for_code`: como
    // `parse_redirect_target` só devolve `Some` quando `code` ou `error` estão
    // presentes, e `error` já é tratado antes, esse branch é inalcançável por
    // qualquer requisição HTTP real.

    mod http_tests {
        use wiremock::matchers::{body_string_contains, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        use super::super::*;

        /// Config mínima apontando para o mock: todo fluxo bate direto no
        /// `token_endpoint` do provedor, sem intermediário.
        fn direct_config(token_endpoint: &str, client_secret: Option<&str>) -> OAuthConfig {
            OAuthConfig {
                client_id: "client-teste".into(),
                auth_endpoint: DROPBOX_AUTH_ENDPOINT.to_string(),
                token_endpoint: token_endpoint.to_string(),
                scope: DROPBOX_SCOPE.to_string(),
                userinfo: UserinfoStrategy::DropboxAccount,
                client_secret: client_secret.map(str::to_string),
                mobile_redirect: None,
                revoke_endpoint: None,
                extra_auth_params: &[],
            }
        }

        #[tokio::test]
        async fn exchange_code_retorna_tokens() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/oauth2/token"))
                .and(body_string_contains("grant_type=authorization_code"))
                .and(body_string_contains("code=auth-code"))
                .and(body_string_contains("code_verifier=verifier-xyz"))
                .and(body_string_contains("client_id=client-teste"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "tok-direto",
                    "expires_in": 3600,
                    "refresh_token": "refresh-direto",
                })))
                .mount(&server)
                .await;

            let config = direct_config(&format!("{}/oauth2/token", server.uri()), None);
            let http = reqwest::Client::new();
            let tokens = exchange_code(
                &http,
                &config,
                "auth-code",
                "verifier-xyz",
                "http://127.0.0.1:9999",
            )
            .await
            .unwrap();

            assert_eq!(tokens.access_token, "tok-direto");
            assert_eq!(tokens.refresh_token.as_deref(), Some("refresh-direto"));
        }

        #[tokio::test]
        async fn exchange_code_inclui_client_secret_quando_configurado() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/oauth2/token"))
                .and(body_string_contains("client_secret=segredo-dev"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "tok-com-secret",
                    "expires_in": 3600,
                })))
                .mount(&server)
                .await;

            let config = direct_config(
                &format!("{}/oauth2/token", server.uri()),
                Some("segredo-dev"),
            );
            let http = reqwest::Client::new();
            exchange_code(
                &http,
                &config,
                "auth-code",
                "verifier-xyz",
                "http://redirect",
            )
            .await
            .unwrap();
        }

        #[tokio::test]
        async fn exchange_code_propaga_erro_http() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/oauth2/token"))
                .respond_with(ResponseTemplate::new(400).set_body_string("invalid_grant"))
                .mount(&server)
                .await;

            let config = direct_config(&format!("{}/oauth2/token", server.uri()), None);
            let http = reqwest::Client::new();
            let err = exchange_code(
                &http,
                &config,
                "auth-code",
                "verifier-xyz",
                "http://redirect",
            )
            .await
            .unwrap_err();

            assert!(
                matches!(err, AppError::Auth(msg) if msg.contains("400") && msg.contains("invalid_grant"))
            );
        }

        #[tokio::test]
        async fn refresh_access_token_retorna_tokens() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/oauth2/token"))
                .and(body_string_contains("grant_type=refresh_token"))
                .and(body_string_contains("refresh_token=refresh-xyz"))
                .and(body_string_contains("client_id=client-teste"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "tok-novo",
                    "expires_in": 1800,
                })))
                .mount(&server)
                .await;

            let config = direct_config(&format!("{}/oauth2/token", server.uri()), None);
            let http = reqwest::Client::new();
            let tokens = refresh_access_token(&http, &config, "refresh-xyz")
                .await
                .unwrap();

            assert_eq!(tokens.access_token, "tok-novo");
            assert_eq!(tokens.expires_in, 1800);
            assert_eq!(tokens.refresh_token, None);
        }

        #[tokio::test]
        async fn refresh_access_token_inclui_client_secret_quando_configurado() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/oauth2/token"))
                .and(body_string_contains("client_secret=segredo-desktop"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "tok-novo",
                    "expires_in": 1800,
                })))
                .mount(&server)
                .await;

            let config = direct_config(
                &format!("{}/oauth2/token", server.uri()),
                Some("segredo-desktop"),
            );
            let http = reqwest::Client::new();
            refresh_access_token(&http, &config, "refresh-xyz")
                .await
                .unwrap();
        }

        #[tokio::test]
        async fn refresh_access_token_propaga_erro_http() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/oauth2/token"))
                .respond_with(ResponseTemplate::new(401))
                .mount(&server)
                .await;

            let config = direct_config(&format!("{}/oauth2/token", server.uri()), None);
            let http = reqwest::Client::new();
            let err = refresh_access_token(&http, &config, "refresh-xyz")
                .await
                .unwrap_err();

            assert!(matches!(err, AppError::ReauthRequired(msg) if msg.contains("401")));
        }

        async fn refresh_error(status: u16, body: &str) -> AppError {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/oauth2/token"))
                .respond_with(ResponseTemplate::new(status).set_body_string(body))
                .mount(&server)
                .await;
            let config = direct_config(&format!("{}/oauth2/token", server.uri()), None);
            refresh_access_token(&reqwest::Client::new(), &config, "refresh-xyz")
                .await
                .unwrap_err()
        }

        #[tokio::test]
        async fn rejected_credentials_require_a_new_sign_in() {
            for code in ["invalid_grant", "invalid_client", "unauthorized_client"] {
                let err = refresh_error(400, &format!(r#"{{"error":"{code}"}}"#)).await;
                assert!(
                    matches!(err, AppError::ReauthRequired(_)),
                    "{code}: {err:?}"
                );
            }
        }

        #[tokio::test]
        async fn temporary_refresh_failures_do_not_require_a_new_sign_in() {
            for (status, body) in [(400, r#"{"error":"invalid_request"}"#), (503, "down")] {
                let err = refresh_error(status, body).await;
                assert!(matches!(err, AppError::Auth(_)), "{status}: {err:?}");
            }
        }

        #[tokio::test]
        async fn post_token_at_retorna_tokens() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/token-direto"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "tok-direto",
                    "expires_in": 3600,
                })))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/token-direto", server.uri());
            let form = [("grant_type", "authorization_code"), ("code", "abc")];
            let tokens = post_token_at(&http, &endpoint, &form).await.unwrap();

            assert_eq!(tokens.access_token, "tok-direto");
        }

        #[tokio::test]
        async fn post_token_at_propaga_erro_http_com_corpo() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/token-direto"))
                .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/token-direto", server.uri());
            let err = post_token_at(&http, &endpoint, &[]).await.unwrap_err();

            assert!(
                matches!(err, AppError::Auth(msg) if msg.contains("500") && msg.contains("boom"))
            );
        }

        #[tokio::test]
        async fn fetch_user_email_at_retorna_email_quando_sucesso() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/userinfo"))
                .and(header("Authorization", "Bearer tok-abc"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "email": "user@example.com" })),
                )
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/userinfo", server.uri());
            let email = fetch_user_email_at(&http, &endpoint, "tok-abc")
                .await
                .unwrap();

            assert_eq!(email.as_deref(), Some("user@example.com"));
        }

        #[tokio::test]
        async fn fetch_user_email_at_retorna_none_quando_http_falha() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/userinfo"))
                .respond_with(ResponseTemplate::new(401))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/userinfo", server.uri());
            let email = fetch_user_email_at(&http, &endpoint, "tok-invalido")
                .await
                .unwrap();

            assert_eq!(email, None);
        }

        #[tokio::test]
        async fn fetch_user_email_at_retorna_none_quando_campo_email_ausente() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/userinfo"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/userinfo", server.uri());
            let email = fetch_user_email_at(&http, &endpoint, "tok-abc")
                .await
                .unwrap();

            assert_eq!(email, None);
        }

        #[tokio::test]
        async fn fetch_dropbox_email_at_faz_post_com_corpo_vazio() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/account"))
                .and(header("Authorization", "Bearer tok-abc"))
                .and(body_string_contains("{}"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "email": "dropbox@example.com" })),
                )
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/account", server.uri());
            let email = fetch_dropbox_email_at(&http, &endpoint, "tok-abc")
                .await
                .unwrap();

            assert_eq!(email.as_deref(), Some("dropbox@example.com"));
        }

        #[tokio::test]
        async fn fetch_dropbox_email_at_retorna_none_quando_http_falha() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/account"))
                .respond_with(ResponseTemplate::new(401))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/account", server.uri());
            let email = fetch_dropbox_email_at(&http, &endpoint, "tok-invalido")
                .await
                .unwrap();

            assert_eq!(email, None);
        }

        #[tokio::test]
        async fn fetch_microsoft_email_at_prefere_o_campo_mail() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/me"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "mail": "ms@example.com",
                    "userPrincipalName": "fallback@example.com",
                })))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/me", server.uri());
            let email = fetch_microsoft_email_at(&http, &endpoint, "tok-abc")
                .await
                .unwrap();

            assert_eq!(email.as_deref(), Some("ms@example.com"));
        }

        #[tokio::test]
        async fn fetch_microsoft_email_at_cai_para_user_principal_name() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/me"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "userPrincipalName": "fallback@example.com",
                })))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/me", server.uri());
            let email = fetch_microsoft_email_at(&http, &endpoint, "tok-abc")
                .await
                .unwrap();

            assert_eq!(email.as_deref(), Some("fallback@example.com"));
        }

        #[tokio::test]
        async fn fetch_microsoft_email_at_retorna_none_quando_http_falha() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/me"))
                .respond_with(ResponseTemplate::new(401))
                .mount(&server)
                .await;

            let http = reqwest::Client::new();
            let endpoint = format!("{}/me", server.uri());
            let email = fetch_microsoft_email_at(&http, &endpoint, "tok-invalido")
                .await
                .unwrap();

            assert_eq!(email, None);
        }
    }
}

#[cfg(test)]
mod deep_link_redirect_tests {
    use tokio::sync::mpsc;

    use super::*;

    fn redirects(urls: &[&str]) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel(8);
        for url in urls {
            tx.try_send(url.to_string()).unwrap();
        }
        rx
    }

    #[tokio::test]
    async fn a_redirect_with_another_state_does_not_end_the_login() {
        let mut rx = redirects(&[
            "app://cb?code=forged&state=other",
            "app://cb?error=access_denied",
            "not a url",
            "app://cb?code=real&state=expected",
        ]);

        let code = wait_for_redirect(&mut rx, "expected").await.unwrap();

        assert_eq!(code, "real");
    }

    #[tokio::test]
    async fn a_refusal_from_the_provider_ends_the_login() {
        let mut rx = redirects(&["app://cb?error=access_denied&state=expected"]);

        let error = wait_for_redirect(&mut rx, "expected").await.unwrap_err();

        assert!(error.to_string().contains("access_denied"), "{error}");
    }

    #[tokio::test]
    async fn a_redirect_without_a_code_is_an_error() {
        let mut rx = redirects(&["app://cb?state=expected"]);

        assert!(wait_for_redirect(&mut rx, "expected").await.is_err());
    }

    #[tokio::test]
    async fn a_closed_channel_ends_the_wait() {
        let mut rx = redirects(&[]);

        assert!(wait_for_redirect(&mut rx, "expected").await.is_err());
    }
}
