//! Autenticação OAuth2 + PKCE com os provedores de storage (Google, Dropbox,
//! Microsoft).
//!
//! `AuthManager` é a única porta de entrada: fluxo interativo de conexão,
//! status, desconexão e `access_token()` com renovação automática (usado
//! pelos módulos `drive`/`dropbox`/`onedrive`). Cada instância é de UM
//! provedor (`ProviderKind::is_oauth() == true`) — a pasta local/rede não usa
//! `AuthManager`. Tokens nunca cruzam a boundary — o frontend só recebe
//! `AuthStatus`.

#![allow(dead_code)]

#[cfg(any(mobile, test))]
pub(crate) mod deep_link;
mod google_scheme;
mod oauth;
mod token_store;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::constants::{
    KEYRING_DROPBOX_REFRESH_TOKEN_KEY, KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
    KEYRING_ONEDRIVE_REFRESH_TOKEN_KEY,
};
use crate::error::{AppError, AppResult};
use crate::remote::ProviderKind;
use crate::secrets::SecretStore;
use oauth::OAuthConfig;

/// Google is always listed, so a build without credentials still explains
/// what is missing when tried.
pub fn available_providers() -> Vec<ProviderKind> {
    providers_with(cfg!(mobile), OAuthConfig::from_env)
}

fn providers_with(
    mobile: bool,
    config_for: impl Fn(ProviderKind) -> Option<OAuthConfig>,
) -> Vec<ProviderKind> {
    let optional = [ProviderKind::Dropbox, ProviderKind::OneDrive];
    std::iter::once(ProviderKind::GoogleDrive)
        .chain(optional.into_iter().filter(|&kind| {
            config_for(kind).is_some_and(|config| !mobile || config.mobile_redirect.is_some())
        }))
        .collect()
}
pub(crate) use token_store::{StoredAuth, TokenStore};

/// Obtenção de tokens + email via o fluxo interativo completo (navegador +
/// rede real). Isolado atrás de um trait para que `connect()` seja testável
/// com um dublê — a implementação real nunca é exercitada em teste.
#[async_trait]
trait AuthorizeFlow: Send + Sync {
    async fn run(
        &self,
        http: &reqwest::Client,
        config: &OAuthConfig,
    ) -> AppResult<(oauth::TokenResponse, Option<String>)>;
}

struct RealAuthorizeFlow;

#[async_trait]
impl AuthorizeFlow for RealAuthorizeFlow {
    async fn run(
        &self,
        http: &reqwest::Client,
        config: &OAuthConfig,
    ) -> AppResult<(oauth::TokenResponse, Option<String>)> {
        let tokens = oauth::authorize_interactive(http, config).await?;
        let email = oauth::fetch_user_email(config.userinfo, http, &tokens.access_token).await;
        Ok((tokens, email))
    }
}

/// Estado da conexão com o provedor de storage exposto ao frontend. (→ ipc.ts)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub connected: bool,
    pub email: Option<String>,
    pub needs_reauth: bool,
}

impl AuthStatus {
    pub(crate) fn disconnected() -> Self {
        Self {
            connected: false,
            email: None,
            needs_reauth: false,
        }
    }
}

/// Renova o access token quando faltar menos que isso para expirar.
const TOKEN_EXPIRY_MARGIN: Duration = Duration::from_secs(60);

struct CachedToken {
    access_token: String,
    expires_at: Instant,
}

/// Chave do keyring para o refresh token deste provedor.
fn keyring_key(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::GoogleDrive => KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
        ProviderKind::Dropbox => KEYRING_DROPBOX_REFRESH_TOKEN_KEY,
        ProviderKind::OneDrive => KEYRING_ONEDRIVE_REFRESH_TOKEN_KEY,
        ProviderKind::LocalFolder => {
            unreachable!("LocalFolder não usa AuthManager (ProviderKind::is_oauth() == false)")
        }
    }
}

/// Drops the refresh tokens of every provider but the active one.
pub fn forget_other_providers(active: ProviderKind, secrets: &dyn SecretStore) -> AppResult<()> {
    for provider in [
        ProviderKind::GoogleDrive,
        ProviderKind::Dropbox,
        ProviderKind::OneDrive,
    ] {
        if provider != active {
            TokenStore::clear(keyring_key(provider), secrets)?;
        }
    }
    Ok(())
}

pub struct AuthManager {
    http: reqwest::Client,
    config: Option<OAuthConfig>,
    keyring_key: &'static str,
    cached: RwLock<Option<CachedToken>>,
    secrets: Arc<dyn SecretStore>,
    authorize_flow: Box<dyn AuthorizeFlow>,
    needs_reauth: AtomicBool,
    /// Token "sempre renovável" para testes de retry: quando setado, uma
    /// invalidação (401) é seguida por uma renovação sem OAuth real — os
    /// testes de `send_with_retry` não precisam mockar o endpoint do provedor.
    #[cfg(test)]
    test_fixed_token: RwLock<Option<String>>,
}

impl AuthManager {
    /// Instância para um provedor OAuth específico (Google/Dropbox/OneDrive).
    pub fn new_for(
        provider: ProviderKind,
        http: reqwest::Client,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        let config = OAuthConfig::from_env(provider);
        if config.is_none() {
            tracing::warn!(
                provider = provider.as_str(),
                "client ID não configurado; conexão indisponível para este provedor"
            );
        }
        Self {
            http,
            config,
            keyring_key: keyring_key(provider),
            cached: RwLock::new(None),
            secrets,
            authorize_flow: Box::new(RealAuthorizeFlow),
            needs_reauth: AtomicBool::new(false),
            #[cfg(test)]
            test_fixed_token: RwLock::new(None),
        }
    }

    /// Atalho para o Google Drive — mantém os call sites/testes existentes
    /// simples quando o provedor já é conhecido em compile-time.
    pub fn new(http: reqwest::Client, secrets: Arc<dyn SecretStore>) -> Self {
        Self::new_for(ProviderKind::GoogleDrive, http, secrets)
    }

    fn config(&self) -> AppResult<&OAuthConfig> {
        self.config.as_ref().ok_or_else(|| {
            AppError::Auth(
                "credenciais OAuth não configuradas para este provedor (veja o README)".into(),
            )
        })
    }

    /// Redirect mobile deste provedor, para o comando Tauri filtrar o deep
    /// link que chega — o `deep-link://new-url` é global, e com três
    /// provedores em schemes diferentes o listener precisa saber qual é o seu.
    #[cfg(mobile)]
    pub fn mobile_redirect(&self) -> AppResult<&str> {
        self.config()?.require_mobile_redirect()
    }

    /// Fluxo interativo completo: navegador → consentimento → tokens.
    /// Persiste o refresh token no keyring e retorna o novo status.
    pub async fn connect(&self) -> AppResult<AuthStatus> {
        let config = self.config()?;
        let (tokens, email) = self.authorize_flow.run(&self.http, config).await?;

        let status = self.finish_connect(tokens, email).await?;
        tracing::info!("conectado ao provedor remoto");
        Ok(status)
    }

    /// Parte final, comum a `connect`/`connect_mobile`, de completar a conexão
    /// já com os tokens em mãos: valida o refresh token, persiste e põe em
    /// cache. Isolada da obtenção dos tokens (rede real) para ser testável.
    async fn finish_connect(
        &self,
        tokens: oauth::TokenResponse,
        email: Option<String>,
    ) -> AppResult<AuthStatus> {
        let refresh_token = tokens.refresh_token.clone().ok_or_else(|| {
            AppError::Auth(
                "o provedor não retornou um refresh token; revogue o acesso do Slot2Sync nas \
                 configurações de segurança da sua conta e conecte novamente"
                    .into(),
            )
        })?;

        let stored = StoredAuth {
            refresh_token,
            email: email.clone(),
        };
        let (secrets, key) = (self.secrets.clone(), self.keyring_key);
        run_blocking(move || TokenStore::save(key, &stored, &*secrets)).await?;

        self.cache_token(&tokens).await;
        self.needs_reauth.store(false, Ordering::SeqCst);

        Ok(AuthStatus {
            connected: true,
            email,
            needs_reauth: false,
        })
    }

    /// Variante mobile do fluxo interativo: usa deep link em vez de TCP loopback.
    /// O chamador (comando Tauri) configura o listener e passa o receptor do canal.
    #[cfg(mobile)]
    pub async fn connect_mobile<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        redirect_rx: tokio::sync::mpsc::Receiver<String>,
    ) -> AppResult<AuthStatus> {
        let config = self.config()?;
        let tokens =
            oauth::authorize_interactive_mobile(&self.http, config, app, redirect_rx).await?;
        let email =
            oauth::fetch_user_email(config.userinfo, &self.http, &tokens.access_token).await;

        let status = self.finish_connect(tokens, email).await?;
        tracing::info!("conectado ao provedor remoto (mobile)");
        Ok(status)
    }

    /// Conectado = existe refresh token no keyring (não exige rede).
    pub async fn status(&self) -> AppResult<AuthStatus> {
        let (secrets, key) = (self.secrets.clone(), self.keyring_key);
        let stored = run_blocking(move || TokenStore::load(key, &*secrets)).await?;
        Ok(match stored {
            Some(auth) => AuthStatus {
                connected: true,
                email: auth.email,
                needs_reauth: self.needs_reauth.load(Ordering::SeqCst),
            },
            None => AuthStatus::disconnected(),
        })
    }

    pub async fn disconnect(&self) -> AppResult<AuthStatus> {
        self.revoke().await;
        let (secrets, key) = (self.secrets.clone(), self.keyring_key);
        run_blocking(move || TokenStore::clear(key, &*secrets)).await?;
        *self.cached.write().await = None;
        self.needs_reauth.store(false, Ordering::SeqCst);
        tracing::info!("desconectado do provedor remoto");
        Ok(AuthStatus::disconnected())
    }

    /// Best effort: being offline must not keep the user signed in.
    async fn revoke(&self) {
        let Some(endpoint) = self
            .config
            .as_ref()
            .and_then(|config| config.revoke_endpoint.as_deref())
        else {
            return;
        };
        let revoked = match self.access_token().await {
            Ok(token) => oauth::revoke_token(&self.http, endpoint, &token).await,
            Err(err) => Err(err),
        };
        if let Err(err) = revoked {
            tracing::warn!(error = %err, "could not revoke the token at the provider");
        }
    }

    /// Access token válido, renovando automaticamente quando necessário.
    /// API interna para o módulo `drive` — nunca exposta ao frontend.
    pub async fn access_token(&self) -> AppResult<String> {
        if let Some(cached) = self.cached.read().await.as_ref() {
            if cached.expires_at > Instant::now() + TOKEN_EXPIRY_MARGIN {
                return Ok(cached.access_token.clone());
            }
        }

        #[cfg(test)]
        if let Some(token) = self.test_fixed_token.read().await.clone() {
            *self.cached.write().await = Some(CachedToken {
                access_token: token.clone(),
                expires_at: Instant::now() + Duration::from_secs(3600),
            });
            return Ok(token);
        }

        let config = self.config()?;
        let (secrets, key) = (self.secrets.clone(), self.keyring_key);
        let stored = run_blocking(move || TokenStore::load(key, &*secrets))
            .await?
            .ok_or_else(|| AppError::Auth("não conectado ao provedor remoto".into()))?;

        let refreshed =
            oauth::refresh_access_token(&self.http, config, &stored.refresh_token).await;
        match &refreshed {
            Ok(_) => self.needs_reauth.store(false, Ordering::SeqCst),
            Err(AppError::ReauthRequired(_)) => self.needs_reauth.store(true, Ordering::SeqCst),
            Err(_) => {}
        }
        let tokens = refreshed?;
        self.keep_rotated_token(&tokens, stored).await;
        self.cache_token(&tokens).await;
        tracing::debug!("access token renovado");
        Ok(tokens.access_token)
    }

    /// Microsoft replaces the refresh token on use. Failing to save it only
    /// costs a new sign-in later, so it does not fail this request.
    async fn keep_rotated_token(&self, tokens: &oauth::TokenResponse, stored: StoredAuth) {
        let Some(rotated) = tokens.refresh_token.clone() else {
            return;
        };
        if rotated == stored.refresh_token {
            return;
        }
        let updated = StoredAuth {
            refresh_token: rotated,
            ..stored
        };
        let (secrets, key) = (self.secrets.clone(), self.keyring_key);
        if let Err(err) = run_blocking(move || TokenStore::save(key, &updated, &*secrets)).await {
            tracing::warn!(error = %err, "could not save the rotated refresh token");
        }
    }

    /// Popula o access token em cache diretamente, sem OAuth — evita que os
    /// testes do `DriveClient` precisem mockar também o endpoint de refresh.
    #[cfg(test)]
    pub(crate) async fn set_test_access_token(&self, token: &str) {
        *self.test_fixed_token.write().await = Some(token.to_string());
        *self.cached.write().await = Some(CachedToken {
            access_token: token.to_string(),
            expires_at: Instant::now() + Duration::from_secs(3600),
        });
    }

    /// Descarta o access token em cache (ex.: após um 401 do Drive),
    /// forçando renovação via refresh token na próxima chamada.
    pub async fn invalidate_cached_token(&self) {
        *self.cached.write().await = None;
    }

    async fn cache_token(&self, tokens: &oauth::TokenResponse) {
        *self.cached.write().await = Some(CachedToken {
            access_token: tokens.access_token.clone(),
            expires_at: Instant::now() + Duration::from_secs(tokens.expires_in),
        });
    }
}

async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Other(format!("tarefa bloqueante abortada: {e}")))?
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use async_trait::async_trait;

    use super::oauth::OAuthConfig;
    use super::token_store::{StoredAuth, TokenStore};
    use super::{AuthManager, AuthorizeFlow, CachedToken};
    use crate::constants::KEYRING_GOOGLE_REFRESH_TOKEN_KEY;
    use crate::error::{AppError, AppResult};
    use crate::secrets::{MemSecrets, SecretStore};

    fn manager(secrets: &Arc<MemSecrets>) -> AuthManager {
        AuthManager::new(reqwest::Client::new(), secrets.clone())
    }

    /// Dublê de `AuthorizeFlow`: nunca toca rede/browser — devolve um
    /// resultado fixo, combinado na hora de montar o `AuthManager` de teste.
    struct FakeAuthorizeFlow(AppResult<(super::oauth::TokenResponse, Option<String>)>);

    impl Clone for FakeAuthorizeFlow {
        fn clone(&self) -> Self {
            match &self.0 {
                Ok((tokens, email)) => FakeAuthorizeFlow(Ok((
                    super::oauth::TokenResponse {
                        access_token: tokens.access_token.clone(),
                        expires_in: tokens.expires_in,
                        refresh_token: tokens.refresh_token.clone(),
                    },
                    email.clone(),
                ))),
                Err(AppError::Auth(msg)) => FakeAuthorizeFlow(Err(AppError::Auth(msg.clone()))),
                Err(_) => FakeAuthorizeFlow(Err(AppError::Auth("falha simulada".into()))),
            }
        }
    }

    #[async_trait]
    impl AuthorizeFlow for FakeAuthorizeFlow {
        async fn run(
            &self,
            _http: &reqwest::Client,
            _config: &OAuthConfig,
        ) -> AppResult<(super::oauth::TokenResponse, Option<String>)> {
            self.clone().0
        }
    }

    /// Constrói um `AuthManager` com uma `OAuthConfig` explícita (em vez da
    /// lida de env por `new`), para exercitar os fluxos de refresh contra um
    /// `wiremock::MockServer` local via `token_endpoint`. O `authorize_flow`
    /// nunca é chamado por esses testes — usa um dublê que sempre falha, para
    /// que qualquer chamada acidental a `connect()` não bata na rede real.
    fn manager_with_config(secrets: &Arc<MemSecrets>, config: Option<OAuthConfig>) -> AuthManager {
        manager_with_flow(
            secrets,
            config,
            FakeAuthorizeFlow(Err(AppError::Auth("não usado neste teste".into()))),
        )
    }

    fn manager_with_flow(
        secrets: &Arc<MemSecrets>,
        config: Option<OAuthConfig>,
        flow: FakeAuthorizeFlow,
    ) -> AuthManager {
        AuthManager {
            http: reqwest::Client::new(),
            config,
            keyring_key: KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            cached: tokio::sync::RwLock::new(None),
            secrets: secrets.clone(),
            authorize_flow: Box::new(flow),
            needs_reauth: Default::default(),
            test_fixed_token: tokio::sync::RwLock::new(None),
        }
    }

    /// Config apontando o token endpoint para `{base_url}/refresh` — o path
    /// que os mocks abaixo registram. Um `base_url` inalcançável
    /// (`http://127.0.0.1:1`) serve aos testes que não devem chegar à rede.
    fn mock_config(base_url: &str) -> OAuthConfig {
        OAuthConfig {
            client_id: "client-de-teste".into(),
            auth_endpoint: "https://example.invalid/auth".into(),
            token_endpoint: format!("{base_url}/refresh"),
            scope: "scope-de-teste".into(),
            userinfo: super::oauth::UserinfoStrategy::GoogleOidc,
            client_secret: None,
            mobile_redirect: None,
            revoke_endpoint: None,
            extra_auth_params: &[],
        }
    }

    async fn manager_with_stored_token(status: u16, body: &str) -> (AuthManager, MockServer) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&server)
            .await;
        let secrets = Arc::new(MemSecrets::default());
        TokenStore::save(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &StoredAuth {
                refresh_token: "stored".into(),
                email: None,
            },
            &*secrets,
        )
        .unwrap();
        let manager = manager_with_config(&secrets, Some(mock_config(&server.uri())));
        (manager, server)
    }

    #[tokio::test]
    async fn rejected_refresh_token_marks_the_status_as_needing_sign_in() {
        let (m, _server) = manager_with_stored_token(400, r#"{"error":"invalid_grant"}"#).await;
        assert!(!m.status().await.unwrap().needs_reauth);

        m.access_token().await.unwrap_err();

        let status = m.status().await.unwrap();
        assert!(status.connected && status.needs_reauth);
    }

    #[tokio::test]
    async fn successful_refresh_clears_the_sign_in_request() {
        let (m, server) = manager_with_stored_token(401, "").await;
        m.access_token().await.unwrap_err();

        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "access_token": "new", "expires_in": 3600 }),
                ),
            )
            .mount(&server)
            .await;
        m.access_token().await.unwrap();

        assert!(!m.status().await.unwrap().needs_reauth);
    }

    #[tokio::test]
    async fn status_desconectado_sem_token_salvo() {
        let secrets = Arc::new(MemSecrets::default());
        let status = manager(&secrets).status().await.unwrap();
        assert!(!status.connected);
        assert!(status.email.is_none());
    }

    #[tokio::test]
    async fn status_conectado_le_email_do_token_salvo() {
        let secrets = Arc::new(MemSecrets::default());
        TokenStore::save(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &StoredAuth {
                refresh_token: "tok".into(),
                email: Some("dev@slot2sync".into()),
            },
            &*secrets,
        )
        .unwrap();

        let status = manager(&secrets).status().await.unwrap();
        assert!(status.connected);
        assert_eq!(status.email.as_deref(), Some("dev@slot2sync"));
    }

    #[tokio::test]
    async fn token_ilegivel_degrada_para_desconectado() {
        let secrets = Arc::new(MemSecrets::default());
        secrets
            .set(KEYRING_GOOGLE_REFRESH_TOKEN_KEY, "não é json")
            .unwrap();

        let status = manager(&secrets).status().await.unwrap();
        assert!(!status.connected, "token corrompido não pode conectar");
    }

    #[tokio::test]
    async fn disconnect_apaga_o_token_persistido() {
        let secrets = Arc::new(MemSecrets::default());
        TokenStore::save(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &StoredAuth {
                refresh_token: "tok".into(),
                email: None,
            },
            &*secrets,
        )
        .unwrap();

        let m = manager(&secrets);
        assert!(m.status().await.unwrap().connected);

        let after = m.disconnect().await.unwrap();
        assert!(!after.connected);
        assert!(secrets
            .get(KEYRING_GOOGLE_REFRESH_TOKEN_KEY)
            .unwrap()
            .is_none());
    }

    #[test]
    fn token_store_roundtrip_persiste_e_limpa() {
        let secrets = MemSecrets::default();
        let auth = StoredAuth {
            refresh_token: "abc".into(),
            email: Some("x@y".into()),
        };

        TokenStore::save(KEYRING_GOOGLE_REFRESH_TOKEN_KEY, &auth, &secrets).unwrap();
        let loaded = TokenStore::load(KEYRING_GOOGLE_REFRESH_TOKEN_KEY, &secrets)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.refresh_token, "abc");
        assert_eq!(loaded.email.as_deref(), Some("x@y"));

        TokenStore::clear(KEYRING_GOOGLE_REFRESH_TOKEN_KEY, &secrets).unwrap();
        assert!(TokenStore::load(KEYRING_GOOGLE_REFRESH_TOKEN_KEY, &secrets)
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn access_token_sem_config_retorna_erro_de_client_id() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, None);

        let err = m.access_token().await.unwrap_err();
        assert!(matches!(err, AppError::Auth(_)));
    }

    #[tokio::test]
    async fn access_token_sem_refresh_token_salvo_retorna_erro() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, Some(mock_config("http://127.0.0.1:1")));

        let err = m.access_token().await.unwrap_err();
        assert!(matches!(err, AppError::Auth(_)));
    }

    #[tokio::test]
    async fn access_token_renova_quando_cache_vazio() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "novo-token",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;

        let secrets = Arc::new(MemSecrets::default());
        TokenStore::save(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &StoredAuth {
                refresh_token: "refresh-antigo".into(),
                email: None,
            },
            &*secrets,
        )
        .unwrap();

        let m = manager_with_config(&secrets, Some(mock_config(&server.uri())));

        let token = m.access_token().await.unwrap();
        assert_eq!(token, "novo-token");
        assert_eq!(
            m.cached.read().await.as_ref().unwrap().access_token,
            "novo-token"
        );
    }

    #[tokio::test]
    async fn access_token_propaga_erro_quando_token_endpoint_falha() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(ResponseTemplate::new(400).set_body_string("refresh_token inválido"))
            .mount(&server)
            .await;

        let secrets = Arc::new(MemSecrets::default());
        TokenStore::save(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &StoredAuth {
                refresh_token: "refresh-invalido".into(),
                email: None,
            },
            &*secrets,
        )
        .unwrap();

        let m = manager_with_config(&secrets, Some(mock_config(&server.uri())));

        let err = m.access_token().await.unwrap_err();
        assert!(matches!(err, AppError::Auth(_)));
    }

    #[tokio::test]
    async fn access_token_renova_quando_cache_esta_no_prazo_de_expirar() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "renovado",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;

        let secrets = Arc::new(MemSecrets::default());
        TokenStore::save(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &StoredAuth {
                refresh_token: "refresh".into(),
                email: None,
            },
            &*secrets,
        )
        .unwrap();

        let m = manager_with_config(&secrets, Some(mock_config(&server.uri())));
        // Cache válido só por mais 10s: dentro da margem de 60s, deve renovar.
        *m.cached.write().await = Some(CachedToken {
            access_token: "quase-vencido".into(),
            expires_at: Instant::now() + Duration::from_secs(10),
        });

        let token = m.access_token().await.unwrap();
        assert_eq!(token, "renovado");
    }

    #[tokio::test]
    async fn access_token_usa_cache_quando_ainda_valido_sem_chamar_rede() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "nao-deveria-ser-usado",
                "expires_in": 3600,
            })))
            .expect(0)
            .mount(&server)
            .await;

        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, Some(mock_config(&server.uri())));
        *m.cached.write().await = Some(CachedToken {
            access_token: "cache-valido".into(),
            expires_at: Instant::now() + Duration::from_secs(3600),
        });

        let token = m.access_token().await.unwrap();
        assert_eq!(token, "cache-valido");
    }

    #[tokio::test]
    async fn set_test_access_token_curto_circuita_refresh_sem_config() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, None);

        m.set_test_access_token("fixo").await;
        let token = m.access_token().await.unwrap();
        assert_eq!(token, "fixo");
    }

    #[tokio::test]
    async fn invalidate_cached_token_nao_remove_test_fixed_token() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, None);

        m.set_test_access_token("fixo").await;
        m.invalidate_cached_token().await;

        assert!(m.cached.read().await.is_none());
        let token = m.access_token().await.unwrap();
        assert_eq!(token, "fixo");
    }

    #[tokio::test]
    async fn disconnect_limpa_cache_em_memoria() {
        let secrets = Arc::new(MemSecrets::default());
        TokenStore::save(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &StoredAuth {
                refresh_token: "r".into(),
                email: None,
            },
            &*secrets,
        )
        .unwrap();

        let m = manager_with_config(&secrets, None);
        *m.cached.write().await = Some(CachedToken {
            access_token: "tok".into(),
            expires_at: Instant::now() + Duration::from_secs(3600),
        });

        m.disconnect().await.unwrap();
        assert!(m.cached.read().await.is_none());
    }

    #[tokio::test]
    async fn connect_falha_sem_client_id_configurado() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, None);

        let err = m.connect().await.unwrap_err();
        assert!(matches!(err, AppError::Auth(_)));
    }

    #[tokio::test]
    async fn connect_persiste_cacheia_e_retorna_status_conectado() {
        let secrets = Arc::new(MemSecrets::default());
        let flow = FakeAuthorizeFlow(Ok((
            super::oauth::TokenResponse {
                access_token: "acesso".into(),
                expires_in: 3600,
                refresh_token: Some("refresh-novo".into()),
            },
            Some("dev@slot2sync".into()),
        )));
        let m = manager_with_flow(&secrets, Some(mock_config("http://127.0.0.1:1")), flow);

        let status = m.connect().await.unwrap();

        assert!(status.connected);
        assert_eq!(status.email.as_deref(), Some("dev@slot2sync"));
        let stored = TokenStore::load(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &*secrets as &dyn SecretStore,
        )
        .unwrap()
        .unwrap();
        assert_eq!(stored.refresh_token, "refresh-novo");
        assert_eq!(
            m.cached.read().await.as_ref().unwrap().access_token,
            "acesso"
        );
    }

    #[tokio::test]
    async fn connect_propaga_erro_do_fluxo_de_autorizacao() {
        let secrets = Arc::new(MemSecrets::default());
        let flow = FakeAuthorizeFlow(Err(AppError::Auth("autorização negada".into())));
        let m = manager_with_flow(&secrets, Some(mock_config("http://127.0.0.1:1")), flow);

        let err = m.connect().await.unwrap_err();
        assert!(matches!(err, AppError::Auth(msg) if msg.contains("negada")));
    }

    #[tokio::test]
    async fn connect_falha_sem_refresh_token_nao_persiste_nada() {
        let secrets = Arc::new(MemSecrets::default());
        let flow = FakeAuthorizeFlow(Ok((
            super::oauth::TokenResponse {
                access_token: "acesso".into(),
                expires_in: 3600,
                refresh_token: None,
            },
            None,
        )));
        let m = manager_with_flow(&secrets, Some(mock_config("http://127.0.0.1:1")), flow);

        let err = m.connect().await.unwrap_err();
        assert!(matches!(err, AppError::Auth(msg) if msg.contains("refresh token")));
        assert!(TokenStore::load(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &*secrets as &dyn SecretStore
        )
        .unwrap()
        .is_none());
    }

    fn tokens(refresh_token: Option<&str>) -> super::oauth::TokenResponse {
        super::oauth::TokenResponse {
            access_token: "acesso".into(),
            expires_in: 3600,
            refresh_token: refresh_token.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn finish_connect_falha_sem_refresh_token() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, None);

        let err = m
            .finish_connect(tokens(None), Some("dev@slot2sync".into()))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Auth(msg) if msg.contains("refresh token")));
        assert!(TokenStore::load(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &*secrets as &dyn SecretStore
        )
        .unwrap()
        .is_none());
    }

    #[tokio::test]
    async fn finish_connect_persiste_cacheia_e_retorna_status_conectado() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, None);

        let status = m
            .finish_connect(tokens(Some("refresh-novo")), Some("dev@slot2sync".into()))
            .await
            .unwrap();

        assert!(status.connected);
        assert_eq!(status.email.as_deref(), Some("dev@slot2sync"));

        let stored = TokenStore::load(
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            &*secrets as &dyn SecretStore,
        )
        .unwrap()
        .unwrap();
        assert_eq!(stored.refresh_token, "refresh-novo");
        assert_eq!(
            m.cached.read().await.as_ref().unwrap().access_token,
            "acesso"
        );
    }

    #[tokio::test]
    async fn finish_connect_aceita_email_ausente() {
        let secrets = Arc::new(MemSecrets::default());
        let m = manager_with_config(&secrets, None);

        let status = m
            .finish_connect(tokens(Some("refresh")), None)
            .await
            .unwrap();

        assert!(status.connected);
        assert!(status.email.is_none());
    }
}

#[cfg(test)]
mod provider_list_tests {
    use super::*;

    fn config(mobile_redirect: Option<&str>) -> OAuthConfig {
        OAuthConfig {
            client_id: "id".into(),
            auth_endpoint: String::new(),
            token_endpoint: String::new(),
            scope: String::new(),
            userinfo: oauth::UserinfoStrategy::GoogleOidc,
            client_secret: None,
            mobile_redirect: mobile_redirect.map(str::to_string),
            revoke_endpoint: None,
            extra_auth_params: &[],
        }
    }

    /// Dropbox has a mobile redirect, OneDrive does not.
    fn both(kind: ProviderKind) -> Option<OAuthConfig> {
        Some(config(
            (kind == ProviderKind::Dropbox).then_some("app://cb"),
        ))
    }

    #[test]
    fn google_is_listed_even_without_any_client() {
        assert_eq!(
            providers_with(false, |_| None),
            vec![ProviderKind::GoogleDrive]
        );
    }

    #[test]
    fn a_provider_with_a_client_is_listed_on_desktop() {
        assert_eq!(
            providers_with(false, both),
            vec![
                ProviderKind::GoogleDrive,
                ProviderKind::Dropbox,
                ProviderKind::OneDrive
            ]
        );
    }

    #[test]
    fn a_phone_also_needs_the_mobile_redirect() {
        assert_eq!(
            providers_with(true, both),
            vec![ProviderKind::GoogleDrive, ProviderKind::Dropbox]
        );
    }

    #[test]
    fn the_build_list_starts_with_google() {
        assert_eq!(
            available_providers().first(),
            Some(&ProviderKind::GoogleDrive)
        );
    }
}

#[cfg(test)]
mod disconnect_tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::secrets::MemSecrets;

    fn save(key: &str, secrets: &MemSecrets) {
        let auth = StoredAuth {
            refresh_token: "stored".into(),
            email: None,
        };
        TokenStore::save(key, &auth, secrets).unwrap();
    }

    async fn manager(server: &MockServer, secrets: &Arc<MemSecrets>) -> AuthManager {
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "fresh",
                "expires_in": 3600,
            })))
            .mount(server)
            .await;
        save(KEYRING_DROPBOX_REFRESH_TOKEN_KEY, secrets);
        AuthManager {
            http: reqwest::Client::new(),
            config: Some(OAuthConfig {
                client_id: "id".into(),
                auth_endpoint: String::new(),
                token_endpoint: format!("{}/refresh", server.uri()),
                scope: String::new(),
                userinfo: oauth::UserinfoStrategy::DropboxAccount,
                client_secret: None,
                mobile_redirect: None,
                revoke_endpoint: Some(format!("{}/revoke", server.uri())),
                extra_auth_params: &[],
            }),
            keyring_key: KEYRING_DROPBOX_REFRESH_TOKEN_KEY,
            cached: Default::default(),
            secrets: secrets.clone(),
            authorize_flow: Box::new(RealAuthorizeFlow),
            needs_reauth: Default::default(),
            test_fixed_token: Default::default(),
        }
    }

    fn stored(key: &str, secrets: &MemSecrets) -> bool {
        TokenStore::load(key, secrets).unwrap().is_some()
    }

    #[tokio::test]
    async fn disconnect_revokes_the_token_and_forgets_it() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/revoke"))
            .and(header("authorization", "Bearer fresh"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let secrets = Arc::new(MemSecrets::default());

        manager(&server, &secrets).await.disconnect().await.unwrap();

        assert!(!stored(KEYRING_DROPBOX_REFRESH_TOKEN_KEY, &secrets));
    }

    #[tokio::test]
    async fn a_failed_revocation_still_disconnects() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/revoke"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let secrets = Arc::new(MemSecrets::default());

        let status = manager(&server, &secrets).await.disconnect().await.unwrap();

        assert!(!status.connected);
        assert!(!stored(KEYRING_DROPBOX_REFRESH_TOKEN_KEY, &secrets));
    }

    #[test]
    fn activating_a_provider_forgets_the_others() {
        let secrets = MemSecrets::default();
        let keys = [
            KEYRING_GOOGLE_REFRESH_TOKEN_KEY,
            KEYRING_DROPBOX_REFRESH_TOKEN_KEY,
            KEYRING_ONEDRIVE_REFRESH_TOKEN_KEY,
        ];
        for key in keys {
            save(key, &secrets);
        }

        forget_other_providers(ProviderKind::Dropbox, &secrets).unwrap();

        assert_eq!(keys.map(|key| stored(key, &secrets)), [false, true, false]);

        forget_other_providers(ProviderKind::LocalFolder, &secrets).unwrap();

        assert_eq!(keys.map(|key| stored(key, &secrets)), [false, false, false]);
    }
}

#[cfg(test)]
mod refresh_rotation_tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::secrets::MemSecrets;

    #[tokio::test]
    async fn a_rotated_refresh_token_replaces_the_stored_one() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "access",
                "refresh_token": "rotated",
                "expires_in": 3600,
            })))
            .mount(&server)
            .await;
        let secrets = Arc::new(MemSecrets::default());
        let auth = StoredAuth {
            refresh_token: "original".into(),
            email: Some("someone@example.com".into()),
        };
        TokenStore::save(KEYRING_ONEDRIVE_REFRESH_TOKEN_KEY, &auth, &*secrets).unwrap();
        let manager = AuthManager {
            http: reqwest::Client::new(),
            config: Some(OAuthConfig {
                client_id: "id".into(),
                auth_endpoint: String::new(),
                token_endpoint: format!("{}/refresh", server.uri()),
                scope: String::new(),
                userinfo: oauth::UserinfoStrategy::MicrosoftGraph,
                client_secret: None,
                mobile_redirect: None,
                revoke_endpoint: None,
                extra_auth_params: &[],
            }),
            keyring_key: KEYRING_ONEDRIVE_REFRESH_TOKEN_KEY,
            cached: Default::default(),
            secrets: secrets.clone(),
            authorize_flow: Box::new(RealAuthorizeFlow),
            needs_reauth: Default::default(),
            test_fixed_token: Default::default(),
        };

        manager.access_token().await.unwrap();

        let stored = TokenStore::load(KEYRING_ONEDRIVE_REFRESH_TOKEN_KEY, &*secrets)
            .unwrap()
            .unwrap();
        assert_eq!(stored.refresh_token, "rotated");
        assert_eq!(stored.email.as_deref(), Some("someone@example.com"));
    }
}
