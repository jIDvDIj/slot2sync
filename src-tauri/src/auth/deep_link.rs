//! Picks the OAuth redirect out of the deep-link plugin's events.

use tauri::{AppHandle, EventId, Listener, Runtime};

/// Emitted by the deep-link plugin with a JSON array of URLs.
pub const DEEP_LINK_EVENT: &str = "deep-link://new-url";

/// First URL in `payload` that is the `expected` redirect. Scheme, host, port
/// and path must be equal: a prefix match would accept `.../oauth2redirectX`.
/// The query is not compared, since it carries `code` and `state`.
pub fn matching_redirect(payload: &str, expected: &str) -> Option<String> {
    let expected = url::Url::parse(expected).ok()?;
    let urls: Vec<String> = serde_json::from_str(payload).ok()?;
    urls.into_iter().find(|candidate| {
        url::Url::parse(candidate).is_ok_and(|url| {
            url.scheme() == expected.scheme()
                && url.host() == expected.host()
                && url.port() == expected.port()
                && url.path() == expected.path()
        })
    })
}

/// Unregisters the listener when dropped, so every exit path of a login
/// (success, error, timeout) releases it.
pub struct ListenerGuard<R: Runtime> {
    app: AppHandle<R>,
    id: EventId,
}

impl<R: Runtime> Drop for ListenerGuard<R> {
    fn drop(&mut self) {
        self.app.unlisten(self.id);
    }
}

pub fn listen_until_dropped<R: Runtime>(
    app: &AppHandle<R>,
    event: &str,
    handler: impl Fn(tauri::Event) + Send + 'static,
) -> ListenerGuard<R> {
    let id = app.listen(event, handler);
    ListenerGuard {
        app: app.clone(),
        id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOGLE: &str = "com.googleusercontent.apps.123-abc:/oauth2redirect";
    const DROPBOX: &str = "db-key123://oauth2redirect";
    const ONEDRIVE: &str = "msauth://com.slot2sync.app/hash%3D";

    fn payload(urls: &[&str]) -> String {
        serde_json::to_string(urls).unwrap()
    }

    #[test]
    fn matches_the_expected_redirect_with_its_query() {
        let url = format!("{GOOGLE}?code=c&state=s");
        assert_eq!(matching_redirect(&payload(&[&url]), GOOGLE), Some(url));
    }

    #[test]
    fn matches_each_provider_redirect_shape() {
        for expected in [GOOGLE, DROPBOX, ONEDRIVE] {
            let url = format!("{expected}?code=c&state=s");
            assert_eq!(
                matching_redirect(&payload(&[&url]), expected),
                Some(url),
                "{expected}"
            );
        }
    }

    #[test]
    fn ignores_another_scheme() {
        let url = "com.other.app:/oauth2redirect?code=c&state=s";
        assert_eq!(matching_redirect(&payload(&[url]), GOOGLE), None);
    }

    #[test]
    fn ignores_another_provider_redirect() {
        let url = format!("{DROPBOX}?code=c&state=s");
        assert_eq!(matching_redirect(&payload(&[&url]), GOOGLE), None);
    }

    #[test]
    fn ignores_a_longer_path_with_the_same_prefix() {
        let url = format!("{GOOGLE}X?code=c&state=s");
        assert_eq!(matching_redirect(&payload(&[&url]), GOOGLE), None);
        let url = format!("{GOOGLE}/extra?code=c");
        assert_eq!(matching_redirect(&payload(&[&url]), GOOGLE), None);
    }

    #[test]
    fn ignores_another_path_on_the_same_scheme() {
        let url = "com.googleusercontent.apps.123-abc:/something-else";
        assert_eq!(matching_redirect(&payload(&[url]), GOOGLE), None);
    }

    #[test]
    fn ignores_another_host() {
        let url = "msauth://com.evil.app/hash%3D?code=c";
        assert_eq!(matching_redirect(&payload(&[url]), ONEDRIVE), None);
        let url = "db-key123://oauth2redirectX?code=c";
        assert_eq!(matching_redirect(&payload(&[url]), DROPBOX), None);
    }

    #[test]
    fn ignores_invalid_payloads() {
        for bad in ["not json", "{}", r#""a string""#, "[1, 2]", ""] {
            assert_eq!(matching_redirect(bad, GOOGLE), None, "{bad}");
        }
    }

    #[test]
    fn picks_the_matching_url_among_several() {
        let good = format!("{GOOGLE}?code=c&state=s");
        let urls = [
            "https://example.com/",
            "not a url",
            "com.other.app:/x",
            good.as_str(),
        ];
        assert_eq!(matching_redirect(&payload(&urls), GOOGLE), Some(good));
    }

    // MockRuntime breaks the test binary on Windows (see sync/mod.rs).
    #[cfg(not(windows))]
    mod guard {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        use tauri::Emitter;

        use super::super::*;

        fn counting(hits: &Arc<AtomicUsize>) -> impl Fn(tauri::Event) + Send + 'static {
            let hits = hits.clone();
            move |_| {
                hits.fetch_add(1, Ordering::SeqCst);
            }
        }

        #[test]
        fn dropping_the_guard_stops_delivery() {
            let app = tauri::test::mock_app();
            let hits = Arc::new(AtomicUsize::new(0));
            let guard = listen_until_dropped(app.handle(), "evt", counting(&hits));

            app.emit("evt", ()).unwrap();
            drop(guard);
            app.emit("evt", ()).unwrap();

            assert_eq!(hits.load(Ordering::SeqCst), 1);
        }

        #[test]
        fn sequential_logins_leave_a_single_live_listener() {
            let app = tauri::test::mock_app();
            let first = Arc::new(AtomicUsize::new(0));
            let second = Arc::new(AtomicUsize::new(0));

            drop(listen_until_dropped(app.handle(), "evt", counting(&first)));
            let guard = listen_until_dropped(app.handle(), "evt", counting(&second));
            app.emit("evt", ()).unwrap();
            drop(guard);
            app.emit("evt", ()).unwrap();

            assert_eq!(first.load(Ordering::SeqCst), 0);
            assert_eq!(second.load(Ordering::SeqCst), 1);
        }
    }
}
