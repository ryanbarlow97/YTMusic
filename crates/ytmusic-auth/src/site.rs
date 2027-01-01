//! The YouTube Music page in an app window, signed in as the app is. What someone does about their account
//! there, such as switching or signing out, counts for the app as well.

use crate::webview::{
    AppWindow, CdpClient, CdpTargetInfo, YOUTUBE_MUSIC_URL, close_browser_best_effort,
    extract_ready_cdp_cookies, fetch_cdp_cookies, is_youtube_music_url,
};
use crate::{AuthCookies, AuthError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use ytmusic_core::Identity;

/// Chromium opens all its tabs and bars around `about:blank`.
const EMPTY_PAGE: &str = "data:text/html,";
const LOOK_EVERY: Duration = Duration::from_secs(2);
const FIRST_PAGE_EVERY: Duration = Duration::from_millis(100);
const FIRST_PAGE_LOOKS: u32 = 50;
/// How often there may be no page at all before the window counts as closed.
const EMPTY_LOOKS: u8 = 2;
/// Nothing until the page has loaded.
const WHO: &str = "document.readyState === 'complete' && window.ytcfg ? {
    isIn: !!ytcfg.get('LOGGED_IN'),
    account: Number(ytcfg.get('SESSION_INDEX')) || 0,
    page: ytcfg.get('DELEGATED_SESSION_ID') || null
} : null";

/// What the page says about who is signed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteSession {
    SignedIn {
        cookies: AuthCookies,
        identity: Identity,
    },
    SignedOut,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Who {
    is_in: bool,
    account: u32,
    page: Option<String>,
}

/// Shows the page until its window is closed or `cancel` is set. `cookies` is the session of the app. The
/// page renews it now and then, and an old one stops working, so `tell` hears of every new one.
pub async fn run_site_window(
    cookies: Option<String>,
    tell: impl Fn(SiteSession) + Send,
    cancel: Arc<AtomicBool>,
) -> Result<(), AuthError> {
    run_site(YOUTUBE_MUSIC_URL, cookies, tell, cancel).await
}

async fn run_site(
    address: &str,
    cookies: Option<String>,
    tell: impl Fn(SiteSession) + Send,
    cancel: Arc<AtomicBool>,
) -> Result<(), AuthError> {
    let mut window = AppWindow::open(EMPTY_PAGE, "1280,860", "ytmusic-site", &cancel).await?;
    for cookie in cookies.as_deref().into_iter().flat_map(cookies_for_site) {
        // One that the browser does not want is no reason to go without the others
        let put = json!({ "cookies": [cookie] });
        let _ = window.cdp.call("Storage.setCookies", put).await;
    }
    let first = first_page(&window).await;
    let first = first.ok_or_else(|| AuthError::WebView("the window has no page".into()))?;
    let mut page = CdpClient::connect(&first).await?;
    page.call("Page.navigate", json!({ "url": address }))
        .await?;

    let mut told: Option<SiteSession> = None;
    let mut last: Option<SiteSession> = None;
    let mut empty = 0;
    while !cancel.load(Ordering::Relaxed) && !window.child.has_exited() {
        tokio::time::sleep(LOOK_EVERY).await;
        let Some(pages) = window.pages().await else {
            break;
        };
        // Closing the last window leaves the browser running on macOS
        empty = if pages.is_empty() { empty + 1 } else { 0 };
        if empty >= EMPTY_LOOKS {
            break;
        }
        let Some(now) = look(&mut window, &pages, address).await else {
            continue;
        };
        // A page that has never been signed in says nothing about the app
        if told.is_none() && now == SiteSession::SignedOut {
            continue;
        }
        if told.as_ref().is_none_or(|told| is_news(told, &now)) {
            tell(now.clone());
            told = Some(now.clone());
        }
        last = Some(now);
    }
    if let Some(last) = last.filter(|_| !cancel.load(Ordering::Relaxed))
        && told.as_ref() != Some(&last)
    {
        tell(last);
    }
    close_browser_best_effort(&mut window.cdp).await;
    window.close().await;
    Ok(())
}

/// The browser answers a little before it has its page.
async fn first_page(window: &AppWindow) -> Option<String> {
    for _ in 0..FIRST_PAGE_LOOKS {
        let pages = window.pages().await?;
        let address = |page: CdpTargetInfo| page.web_socket_debugger_url;
        if let Some(first) = pages.into_iter().find_map(address) {
            return Some(first);
        }
        tokio::time::sleep(FIRST_PAGE_EVERY).await;
    }
    None
}

async fn look(
    window: &mut AppWindow,
    pages: &[CdpTargetInfo],
    address: &str,
) -> Option<SiteSession> {
    let is_site = |page: &&CdpTargetInfo| {
        is_youtube_music_url(&page.url) || (cfg!(test) && page.url.starts_with(address))
    };
    let page = pages.iter().find(is_site)?;
    let page = page.web_socket_debugger_url.as_deref()?;
    let ask = json!({ "expression": WHO, "returnByValue": true });
    let mut asked = CdpClient::connect(page).await.ok()?;
    let who = asked.call("Runtime.evaluate", ask).await.ok()?;
    let who: Who = serde_json::from_value(who["result"]["value"].clone()).ok()?;
    if !who.is_in {
        return Some(SiteSession::SignedOut);
    }
    let cookies = fetch_cdp_cookies(&mut window.cdp, Some(page)).await.ok()?;
    Some(SiteSession::SignedIn {
        cookies: extract_ready_cdp_cookies(&cookies)?,
        identity: Identity {
            account: who.account,
            page: who.page,
        },
    })
}

/// Some cookies change with every request and mean nothing by it.
fn is_news(before: &SiteSession, now: &SiteSession) -> bool {
    let what_counts = |session: &SiteSession| match session {
        SiteSession::SignedOut => None,
        SiteSession::SignedIn { cookies, identity } => {
            let cookies = pairs(&cookies.raw_header);
            let cookies = cookies.filter(|(name, _)| !name.ends_with("SIDCC"));
            let owned = |(name, value): (&str, &str)| (name.to_owned(), value.to_owned());
            let cookies: BTreeMap<String, String> = cookies.map(owned).collect();
            Some((cookies, identity.clone()))
        }
    };
    what_counts(before) != what_counts(now)
}

fn pairs(header: &str) -> impl Iterator<Item = (&str, &str)> {
    let pairs = header.split(';').filter_map(|pair| pair.split_once('='));
    pairs.map(|(name, value)| (name.trim(), value.trim()))
}

fn cookies_for_site(header: &str) -> Vec<Value> {
    /// What scripts may read, which the page needs for its requests.
    const OPEN: [&str; 6] = ["SAPISID", "APISID", "SID", "SIDCC", "PREF", "SOCS"];
    let cookie = |(name, value): (&str, &str)| {
        let is_open = OPEN.contains(&name) || name.ends_with("PAPISID");
        let mut cookie = json!({
            "name": name,
            "value": value,
            "url": YOUTUBE_MUSIC_URL,
            "path": "/",
            "secure": true,
            "httpOnly": !is_open,
        });
        if !name.starts_with("__Host-") {
            cookie["domain"] = ".youtube.com".into();
        }
        cookie
    };
    pairs(header).map(cookie).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(header: &str, account: u32) -> SiteSession {
        SiteSession::SignedIn {
            cookies: AuthCookies {
                raw_header: header.to_owned(),
                sapisid: "a".to_owned(),
            },
            identity: Identity {
                account,
                page: None,
            },
        }
    }

    #[test]
    fn only_what_matters_of_a_session_is_news() {
        let before = session("SAPISID=a; __Secure-1PSIDTS=1; SIDCC=1", 0);
        let busy = session("SIDCC=2; __Secure-1PSIDTS=1; SAPISID=a", 0);
        let renewed = session("SAPISID=a; __Secure-1PSIDTS=2; SIDCC=1", 0);
        assert!(!is_news(&before, &busy));
        assert!(is_news(&before, &renewed));
        assert!(is_news(
            &before,
            &session("SAPISID=a; __Secure-1PSIDTS=1", 1)
        ));
        assert!(is_news(&before, &SiteSession::SignedOut));
    }

    #[test]
    fn the_page_gets_the_session_and_scripts_only_what_they_need() {
        let given = cookies_for_site("SAPISID=a/b=; HSID=c; __Host-x=d; __Secure-3PAPISID=e");
        let of = |name: &str| given.iter().find(|cookie| cookie["name"] == name).unwrap();
        assert_eq!(of("SAPISID")["value"], "a/b=");
        assert_eq!(of("SAPISID")["httpOnly"], false);
        assert_eq!(of("__Secure-3PAPISID")["httpOnly"], false);
        assert_eq!(of("HSID")["httpOnly"], true);
        assert_eq!(of("HSID")["domain"], ".youtube.com");
        assert_eq!(of("__Host-x")["domain"], Value::Null);
    }
}
