//! The macOS backend: an `NSWindow` whose content view is a `WKWebView` over a non-persistent data
//! store. AppKit and WebKit are main-thread only, and so is every call here; WebKit runs the cookie
//! completion on the main thread too, which is what lets `Fetch` sit in an `Rc`.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{NonNull, null_mut};
use std::rc::Rc;

use anyhow::{Context as _, Result, bail};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{ClassType as _, MainThreadMarker, MainThreadOnly as _, msg_send, sel};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
use objc2_foundation::{
    NSArray, NSHTTPCookie, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKHTTPCookieStore, WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration,
    WKWebsiteDataStore,
};

use crate::native::{Fetch, HEIGHT, MIN_HEIGHT, MIN_WIDTH, Reading, WIDTH};
use crate::{Cookie, Proxy, Scheme, Target};

/// Safari's own user agent. WebKit's default leaves out the `Version/… Safari/…` tail, and
/// Google refuses to sign in a browser it reads as embedded.
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";

pub(crate) fn supported() -> bool {
    true
}

pub(crate) struct Window {
    window: Retained<NSWindow>,
    view: Retained<WKWebView>,
    cookies: Retained<WKHTTPCookieStore>,
    fetch: Rc<RefCell<Fetch>>,
    /// Whether the window was put on the screen. A scripted window never is, and an invisible
    /// window would otherwise read as one the user had closed.
    shown: bool,
    /// Whether `close` has been called. This is what `closed` answers for a hidden window.
    dismissed: Rc<RefCell<bool>>,
}

impl Window {
    pub(crate) fn open(target: &Target, proxy: Option<&Proxy>) -> Result<Self> {
        let mtm =
            MainThreadMarker::new().context("the sign-in window has to open on the main thread")?;
        let url = NSURL::URLWithString(&NSString::from_str(&target.url))
            .context("cannot parse the sign-in url")?;
        let frame = NSRect::new(
            NSPoint::new(0., 0.),
            NSSize::new(f64::from(WIDTH), f64::from(HEIGHT)),
        );

        // The view copies the configuration, so the store is read back off the view afterwards.
        let configuration = unsafe { WKWebViewConfiguration::new(mtm) };
        let store = unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) };
        if let Some(proxy) = proxy {
            route(&store, proxy)?;
        }
        unsafe { configuration.setWebsiteDataStore(&store) };
        let view = unsafe {
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &configuration)
        };
        let agent = target.agent.as_deref().unwrap_or(USER_AGENT);
        unsafe { view.setCustomUserAgent(Some(&NSString::from_str(agent))) };
        let styling = crate::styling(target);
        for source in target.script.iter().chain(&styling) {
            // The view copied the configuration, so the script goes into the copy it kept.
            let script = unsafe {
                WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(source),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                )
            };
            unsafe {
                view.configuration()
                    .userContentController()
                    .addUserScript(&script)
            };
        }
        let cookies = unsafe { view.configuration().websiteDataStore().httpCookieStore() };

        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // Closing must not free the window under the `Retained` this struct holds.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(&target.title));
        window.setMinSize(NSSize::new(f64::from(MIN_WIDTH), f64::from(MIN_HEIGHT)));
        window.setContentView(Some(&view));
        window.center();
        // A background window is never looked at. WebKit drives a view in a window that was never
        // ordered front all the same, so it stays off the screen.
        if target.shown {
            window.makeKeyAndOrderFront(None);
        }
        unsafe { view.loadRequest(&NSURLRequest::requestWithURL(&url)) };

        Ok(Self {
            window,
            view,
            cookies,
            fetch: Rc::new(RefCell::new(Fetch::Idle)),
            shown: target.shown,
            dismissed: Rc::new(RefCell::new(false)),
        })
    }

    /// True once the window is gone. A window the user can see is gone when it is neither visible
    /// nor miniaturized; one that was never shown is gone only when the app closes it.
    pub(crate) fn closed(&self) -> bool {
        match self.shown {
            true => !self.window.isVisible() && !self.window.isMiniaturized(),
            false => *self.dismissed.borrow(),
        }
    }

    pub(crate) fn host(&self) -> Option<String> {
        let url = unsafe { self.view.URL() }?;
        url.host().map(|host| host.to_string())
    }

    /// Hands back a finished cookie fetch, or starts one when none is in flight.
    pub(crate) fn fetch(&mut self) -> Option<Vec<Cookie>> {
        let reading = self.fetch.borrow_mut().take();
        match reading {
            Reading::Done(cookies) => return Some(cookies),
            Reading::Waiting => return None,
            Reading::Start => {}
        }
        let slot = self.fetch.clone();
        let done = RcBlock::new(move |found: NonNull<NSArray<NSHTTPCookie>>| {
            let found = unsafe { found.as_ref() };
            let cookies = found
                .iter()
                .map(|cookie| Cookie {
                    name: cookie.name().to_string(),
                    value: cookie.value().to_string(),
                    domain: cookie.domain().to_string(),
                })
                .collect();
            *slot.borrow_mut() = Fetch::Done(cookies);
        });
        unsafe { self.cookies.getAllCookies(&done) };
        None
    }

    /// Navigates the view to `url`; a url that does not parse is ignored.
    pub(crate) fn load(&self, url: &str) {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
            return;
        };
        unsafe { self.view.loadRequest(&NSURLRequest::requestWithURL(&url)) };
    }

    /// Evaluates `script` in the page world, where the user script runs too.
    pub(crate) fn run(&self, script: &str) {
        unsafe {
            self.view
                .evaluateJavaScript_completionHandler(&NSString::from_str(script), None)
        };
    }

    pub(crate) fn close(&self) {
        if !self.closed() {
            self.window.close();
        }
        *self.dismissed.borrow_mut() = true;
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

/// Network.framework's proxy calls, which came with macOS 14 along with WebKit taking a proxy
/// from them. They are looked up when a window needs a proxy, since the app still starts on older
/// systems, where such a window stays shut.
struct Network {
    endpoint: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void,
    http: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
    socks: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    credentials: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char),
    release: unsafe extern "C" fn(*mut c_void),
}

impl Network {
    fn load() -> Option<Self> {
        if !WKWebsiteDataStore::class().responds_to(sel!(setProxyConfigurations:)) {
            return None;
        }
        let path = c"/System/Library/Frameworks/Network.framework/Network";
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return None;
        }
        unsafe {
            Some(Self {
                endpoint: symbol(handle, c"nw_endpoint_create_host")?,
                http: symbol(handle, c"nw_proxy_config_create_http_connect")?,
                socks: symbol(handle, c"nw_proxy_config_create_socksv5")?,
                credentials: symbol(handle, c"nw_proxy_config_set_username_and_password")?,
                release: symbol(handle, c"nw_release")?,
            })
        }
    }
}

/// Resolves one function of `handle`.
unsafe fn symbol<T>(handle: *mut c_void, name: &CStr) -> Option<T> {
    assert!(size_of::<T>() == size_of::<*mut c_void>());
    let found = unsafe { libc::dlsym(handle, name.as_ptr()) };
    (!found.is_null()).then(|| unsafe { std::mem::transmute_copy(&found) })
}

/// Sends every page `store` loads through `proxy`. A proxy this macOS cannot hand a window is an
/// error, so the window stays shut rather than going around it.
fn route(store: &WKWebsiteDataStore, proxy: &Proxy) -> Result<()> {
    let configurations = NSArray::from_retained_slice(&[Network::describe(proxy)?]);
    let () = unsafe { msg_send![store, setProxyConfigurations: &*configurations] };
    Ok(())
}

impl Network {
    /// `proxy` as Network.framework describes one, for WebKit to go through.
    fn describe(proxy: &Proxy) -> Result<Retained<AnyObject>> {
        let network =
            Self::load().context("a browser window goes through a proxy from macOS 14 on")?;
        network.config(proxy)
    }

    fn config(&self, proxy: &Proxy) -> Result<Retained<AnyObject>> {
        if !matches!(proxy.scheme, Scheme::Http | Scheme::Socks5) {
            bail!("a browser window on macOS cannot go through a SOCKS4 proxy");
        }
        let endpoint = self.endpoint(proxy)?;
        let config = unsafe {
            if proxy.scheme == Scheme::Http {
                (self.http)(endpoint, null_mut())
            } else {
                (self.socks)(endpoint)
            }
        };
        unsafe { (self.release)(endpoint) };
        // a proxy configuration is an Objective-C object, handed over retained once
        let config = unsafe { Retained::from_raw(config.cast::<AnyObject>()) }
            .context("cannot describe the proxy to WebKit")?;
        if let Some((user, password)) = &proxy.credentials {
            let user = CString::new(user.as_str())?;
            let password = CString::new(password.as_str())?;
            let raw = Retained::as_ptr(&config).cast_mut().cast();
            unsafe { (self.credentials)(raw, user.as_ptr(), password.as_ptr()) };
        }
        Ok(config)
    }

    /// The proxy's host and port, retained once for the caller to release.
    fn endpoint(&self, proxy: &Proxy) -> Result<*mut c_void> {
        let host = CString::new(proxy.host.trim_matches(['[', ']']))?;
        let port = CString::new(proxy.port.to_string())?;
        let endpoint = unsafe { (self.endpoint)(host.as_ptr(), port.as_ptr()) };
        if endpoint.is_null() {
            bail!("cannot name the proxy to WebKit");
        }
        Ok(endpoint)
    }
}

#[cfg(test)]
mod tests {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_foundation::NSString;

    use super::Network;
    use crate::{Proxy, Scheme};

    /// What Network.framework says of the configuration it builds for a proxy on [::1]:3128,
    /// which names its kind and its address.
    fn described(scheme: Scheme, credentials: Option<(&str, &str)>) -> Option<String> {
        let proxy = Proxy {
            scheme,
            host: "[::1]".to_owned(),
            port: 3128,
            credentials: credentials.map(|(user, password)| (user.to_owned(), password.to_owned())),
        };
        let config = Network::describe(&proxy).ok()?;
        let text: Retained<NSString> = unsafe { msg_send![&*config, description] };
        Some(text.to_string())
    }

    #[test]
    fn network_framework_describes_an_http_or_socks5_proxy_and_no_socks4_one() {
        let http = described(Scheme::Http, None).expect("an http proxy");
        let socks = described(Scheme::Socks5, Some(("u", "p"))).expect("a socks5 proxy");
        assert!(
            http.starts_with("http_connect") && http.contains("::1.3128"),
            "{http}"
        );
        assert!(socks.starts_with("socksv5"), "{socks}");
        assert_eq!(described(Scheme::Socks4a, None), None);
    }
}
