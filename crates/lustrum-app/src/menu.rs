use gpui_kit::{App, KeyBinding, Menu, MenuItem, SystemMenuType, Window, actions};

actions!(lustrum, [Hide, HideOthers, ShowAll, Quit, Minimise, CloseWindow]);

/// The menus that every app has on macOS.
pub fn set(cx: &mut App) {
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Minimise, cx| with_active_window(cx, |window| window.minimize_window()));
    cx.on_action(|_: &CloseWindow, cx| with_active_window(cx, Window::remove_window));
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-m", Minimise, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
    ]);
    cx.set_menus([
        Menu::new("Lustrum").items([
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Lustrum", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Lustrum", Quit),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimise", Minimise),
            MenuItem::action("Close Window", CloseWindow),
        ]),
    ]);
}

fn with_active_window(cx: &mut App, act: impl FnOnce(&mut Window) + 'static) {
    // An action comes from within an update of its window, which can't be updated again before that is over.
    cx.defer(|cx| {
        if let Some(window) = cx.active_window() {
            window.update(cx, |_, window, _| act(window)).ok();
        }
    });
}
