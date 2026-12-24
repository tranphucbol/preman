//! A desktop portal that knows the colour scheme and nothing else, for `src/system_mode.rs`'s tests
//! and, as a process of its own (`main.rs`), for the end-to-end spec. The names are spelled out
//! here too, so a wrong one in the app is not wrong in its test as well.

use gtk::gio::prelude::*;
use gtk::gio::{
    Cancellable, DBusAuthObserver, DBusCallFlags, DBusConnection, DBusConnectionFlags, DBusNodeInfo, IOErrorEnum,
};
use gtk::glib::{Error, Variant, VariantTy};

const NAME: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const NAMESPACE: &str = "org.freedesktop.appearance";
pub const COLOR_SCHEME: &str = "color-scheme";
const TIMEOUT_MS: i32 = 5_000;

pub fn connect(address: &str) -> Result<DBusConnection, Error> {
    DBusConnection::for_address_sync(
        address,
        DBusConnectionFlags::AUTHENTICATION_CLIENT | DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None::<&DBusAuthObserver>,
        Cancellable::NONE,
    )
}

/// Takes the portal's name on the bus at `address` and answers `method` alone, with what `answer`
/// gives, or never. Answers go out from the thread's main context.
pub fn serve(
    address: &str,
    method: &str,
    answer: impl Fn() -> Option<Variant> + Send + Sync + 'static,
) -> Result<DBusConnection, Error> {
    let node = DBusNodeInfo::for_xml(&format!(
        r#"<node><interface name="{SETTINGS}"><method name="{method}">
        <arg type="s" direction="in"/><arg type="s" direction="in"/>
        <arg type="v" direction="out"/></method></interface></node>"#
    ))?;
    let settings = node
        .lookup_interface(SETTINGS)
        .ok_or_else(|| Error::new(IOErrorEnum::Failed, "the interface was not in its own description"))?;
    let bus = connect(address)?;
    bus.register_object(
        PATH,
        &settings,
        move |_, _, _, _, _, asked, invocation| {
            if asked != (NAMESPACE, COLOR_SCHEME).to_variant() {
                invocation.return_dbus_error("org.freedesktop.portal.Error.NotFound", "no such setting");
                return;
            }
            match answer() {
                Some(answer) => invocation.return_value(Some(&Variant::tuple_from_iter([answer.to_variant()]))),
                None => std::mem::forget(invocation),
            }
        },
        |_, _, _, _, _| ().to_variant(),
        |_, _, _, _, _, _| false,
    )?;
    bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        Some(&(NAME, 0_u32).to_variant()),
        None::<&VariantTy>,
        DBusCallFlags::NONE,
        TIMEOUT_MS,
        Cancellable::NONE,
    )?;
    Ok(bus)
}

/// Says on the bus that `key` changed to `value`.
pub fn announce(bus: &DBusConnection, key: &str, value: u32) -> Result<(), Error> {
    let change = Variant::tuple_from_iter([
        NAMESPACE.to_variant(),
        key.to_variant(),
        value.to_variant().to_variant(),
    ]);
    bus.emit_signal(None, PATH, SETTINGS, "SettingChanged", Some(&change))
}
