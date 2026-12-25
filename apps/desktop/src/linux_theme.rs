//! The Linux Settings portal reports the desktop's preferred color scheme.
//! Winit does not supply it for X11 or Wayland in the current locked version.
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui::{Context, Theme, ThemePreference};
use zbus::zvariant::{OwnedValue, Value};

const READ_TIMEOUT: Duration = Duration::from_millis(750);
const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

fn scheme(value: &Value<'_>) -> Theme {
    match value {
        Value::U32(2) => Theme::Light,
        // 0 means no preference, 1 means dark. Unknown values and types fall back.
        _ => Theme::Dark,
    }
}

async fn portal_theme() -> zbus::Result<Theme> {
    let connection = zbus::Connection::session().await?;
    let proxy = zbus::Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await?;
    let key = ("org.freedesktop.appearance", "color-scheme");
    match proxy.call::<_, _, OwnedValue>("ReadOne", &key).await {
        Ok(value) => Ok(scheme(&value)),
        // Older portals only support Read, whose historical wire format wraps
        // the setting in an extra variant (portal Settings v1).
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.freedesktop.DBus.Error.UnknownMethod" =>
        {
            let value: OwnedValue = proxy.call("Read", &key).await?;
            Ok(match &*value {
                Value::Value(inner) => scheme(inner),
                other => scheme(other),
            })
        }
        Err(error) => Err(error),
    }
}

fn read_theme() -> Theme {
    // Bound the whole query: bus connection/authentication, portal activation
    // and method reply, including the optional legacy call.
    async_io::block_on(futures_lite::future::or(
        async { portal_theme().await.unwrap_or(Theme::Dark) },
        async {
            async_io::Timer::after(READ_TIMEOUT).await;
            Theme::Dark
        },
    ))
}

pub(crate) struct SystemTheme {
    last: Theme,
    next_read: Instant,
    pending: Option<JoinHandle<Theme>>,
    discard_pending: bool,
}

impl SystemTheme {
    pub(crate) fn new(ctx: &Context) -> Self {
        // A single bounded startup read gives the first frame the system theme.
        let last = read_theme();
        ctx.set_theme(last);
        Self {
            last,
            next_read: Instant::now() + REFRESH_INTERVAL,
            pending: None,
            discard_pending: false,
        }
    }

    pub(crate) fn update(&mut self, ctx: &Context, preference: ThemePreference, changed: bool) {
        let system = preference == ThemePreference::System;
        if changed {
            // An in-flight read from a previous selection must not overwrite
            // a manual choice or serve as a fresh read after returning to System.
            self.discard_pending = self.pending.is_some();
            self.next_read = Instant::now();
            if system {
                ctx.set_theme(self.last);
            } else {
                ctx.set_theme(preference);
            }
        }
        if self.pending.as_ref().is_some_and(JoinHandle::is_finished) {
            let theme = self.pending.take().unwrap().join().unwrap_or(Theme::Dark);
            if system && !self.discard_pending {
                self.last = theme;
                if ctx.theme() != theme {
                    ctx.set_theme(theme);
                }
                self.next_read = Instant::now() + REFRESH_INTERVAL;
            }
            self.discard_pending = false;
        }
        if !system {
            return;
        }
        if self.pending.is_none() && Instant::now() >= self.next_read {
            let repaint = ctx.clone();
            self.pending = thread::Builder::new()
                .name("system-theme".into())
                .spawn(move || {
                    let theme = read_theme();
                    repaint.request_repaint();
                    theme
                })
                .ok();
            if self.pending.is_none() {
                self.last = Theme::Dark;
                ctx.set_theme(self.last);
                self.next_read = Instant::now() + REFRESH_INTERVAL;
            }
        }
        // An idle UI wakes only at the next poll, or briefly while a read is
        // pending. The I/O is never performed on the per-frame UI path.
        ctx.request_repaint_after(if self.pending.is_some() {
            Duration::from_millis(50)
        } else {
            self.next_read.saturating_duration_since(Instant::now())
        });
    }
}

impl Drop for SystemTheme {
    fn drop(&mut self) {
        // Each read is bounded, so normal shutdown also reaps the last worker.
        if let Some(pending) = self.pending.take() {
            let _ = pending.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_color_scheme_has_explicit_light_and_safe_dark_fallback() {
        for (value, expected) in [
            (Value::U32(0), Theme::Dark),
            (Value::U32(1), Theme::Dark),
            (Value::U32(2), Theme::Light),
            (Value::U32(3), Theme::Dark),
            (Value::U32(u32::MAX), Theme::Dark),
            (Value::U64(2), Theme::Dark),
            (Value::Bool(true), Theme::Dark),
        ] {
            assert_eq!(scheme(&value), expected);
        }
    }
}
