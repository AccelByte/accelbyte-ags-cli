//! Known AGS deployments, recognised by their Base URL.
//!
//! One place answers "which deployment is this Base URL?", so every caller
//! that treats a deployment differently (telemetry routing, login defaults)
//! agrees on the same host match.

/// Host of the Xsolla deployment. Studio subdomains of it match too.
const XSOLLA_HOST: &str = "gamingservices.xsolla.com";

/// Matches the host exactly or as a dot-delimited suffix, never as a bare
/// substring, and ignores the trailing dot of a fully qualified host.
/// Case-insensitive because `url::Url` lowercases hosts. A value without a
/// scheme does not parse and is not Xsolla's; stored base URLs always have one,
/// because `is_valid_base_url` requires `http(s)`.
pub(crate) fn is_xsolla_base_url(base_url: &str) -> bool {
    url::Url::parse(base_url).is_ok_and(|url| {
        url.host_str().is_some_and(|host| {
            let host = host.strip_suffix('.').unwrap_or(host);
            host == XSOLLA_HOST || host.ends_with(&format!(".{XSOLLA_HOST}"))
        })
    })
}

/// Public IAM client in the root namespace of the Xsolla deployment, where
/// that deployment keeps admin accounts. IAM looks for the account in the
/// namespace of the client used to sign in, so a client from a game namespace
/// cannot sign an admin in there. It is a public client: it has no secret.
pub const XSOLLA_ROOT_PUBLIC_CLIENT_ID: &str = "ba70ca015fa24d7782340756ccbca1a3";

/// The built-in IAM client a browser login uses on `base_url` when no client
/// ID comes from `--client-id`, `AGS_CLIENT_ID` or the profile. `None` when
/// the Base URL has no built-in client, or is not HTTPS: the login sends the
/// authorization code and the PKCE verifier to the Base URL, so the CLI never
/// picks a client for the user that would send them in clear text.
pub fn builtin_login_client_id(base_url: &str) -> Option<&'static str> {
    let is_https = url::Url::parse(base_url).is_ok_and(|url| url.scheme() == "https");
    (is_https && is_xsolla_base_url(base_url)).then_some(XSOLLA_ROOT_PUBLIC_CLIENT_ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_login_client_id_is_set_for_the_xsolla_host_only() {
        for base_url in [
            "https://gamingservices.xsolla.com",
            "https://gamingservices.xsolla.com/",
            "https://GamingServices.Xsolla.com",
        ] {
            assert_eq!(
                builtin_login_client_id(base_url),
                Some(XSOLLA_ROOT_PUBLIC_CLIENT_ID),
                "{base_url} should have the built-in client"
            );
        }
        for base_url in [
            "https://evilgamingservices.xsolla.com",
            "https://gamingservices.xsolla.com.example.com",
            "https://demo-game.prod.gamingservices.accelbyte.io",
            "gamingservices.xsolla.com",
        ] {
            assert_eq!(
                builtin_login_client_id(base_url),
                None,
                "{base_url} should have no built-in client"
            );
        }
    }

    #[test]
    fn test_is_xsolla_base_url_matches_the_host_and_its_subdomains_only() {
        assert!(is_xsolla_base_url("https://gamingservices.xsolla.com"));
        assert!(is_xsolla_base_url(
            "https://studio.gamingservices.xsolla.com/"
        ));
        assert!(is_xsolla_base_url("https://GamingServices.Xsolla.com"));
        assert!(is_xsolla_base_url("https://gamingservices.xsolla.com./"));
        assert!(!is_xsolla_base_url("https://evilgamingservices.xsolla.com"));
        assert!(!is_xsolla_base_url(
            "https://gamingservices.xsolla.com.example.com"
        ));
        assert!(!is_xsolla_base_url(
            "https://studio.prod.gamingservices.accelbyte.io"
        ));
        assert!(!is_xsolla_base_url("gamingservices.xsolla.com"));
    }

    /// The browser login sends the authorization code and the PKCE verifier
    /// to the Base URL, so the built-in client is chosen only over HTTPS.
    #[test]
    fn builtin_login_client_id_needs_https() {
        for base_url in [
            "http://gamingservices.xsolla.com",
            "http://studio.gamingservices.xsolla.com/",
            "HTTP://GamingServices.Xsolla.com",
        ] {
            assert_eq!(
                builtin_login_client_id(base_url),
                None,
                "{base_url} is not HTTPS and should have no built-in client"
            );
        }
        assert_eq!(
            builtin_login_client_id("https://studio.gamingservices.xsolla.com/"),
            Some(XSOLLA_ROOT_PUBLIC_CLIENT_ID)
        );
    }
}
