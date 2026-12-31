use windows::Win32::{
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{GetClientRect, WS_MAXIMIZE},
};

use super::fullscreen::{
    client_fills, fills_screen, fullscreen_owner_chain, intersects, is_lock_app,
    is_shell_overlay_host, reaches_into,
};
use super::*;

#[test]
fn a_running_program_is_found_by_its_full_path() -> std::io::Result<()> {
    let this = normalize_id(&std::env::current_exe()?.to_string_lossy());
    assert!(is_running(&this));
    // Same file name, another folder: not the same program.
    let elsewhere = format!(
        "c:\\no-such-folder\\{}",
        this.rsplit('\\').next().unwrap_or_default()
    );
    assert!(!is_running(&elsewhere));
    assert!(!is_running(
        "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
    ));
    Ok(())
}

/// Read-only: lists the desktop's windows as the dock does, with other
/// workspaces shown, which also lets in what the shell only cloaks.
#[test]
#[ignore = "reads the live desktop's windows; needs Windows' input host running"]
fn native_windows_own_input_host_is_never_an_app() {
    let listed = WindowTracker::default().list_with_workspaces(true);
    for window in listed {
        let mut pid = 0u32;
        // SAFETY: Read-only query; a closed window just leaves `pid` 0.
        unsafe { GetWindowThreadProcessId(HWND(window.hwnd as *mut _), Some(&mut pid)) };
        let image = process_image(pid).unwrap_or_default();
        assert!(!is_shell_overlay_host(&image), "listed {image}");
    }
}

#[test]
fn only_windows_under_the_menu_bar_drop_below_it() {
    let rect = |left, top, right, bottom| RECT {
        left,
        top,
        right,
        bottom,
    };
    let bar = rect(0, 0, 1920, 35);
    // A popup opened at the top of the screen (issue #53).
    assert_eq!(drop_below(rect(300, 0, 900, 700), bar), Some(35));
    // Partly under it, or above the screen.
    assert_eq!(drop_below(rect(300, 20, 900, 700), bar), Some(15));
    assert_eq!(drop_below(rect(300, -40, 900, 700), bar), Some(75));
    // Already below the bar, touching it, or on another monitor.
    assert_eq!(drop_below(rect(300, 35, 900, 700), bar), None);
    assert_eq!(drop_below(rect(300, 200, 900, 700), bar), None);
    assert_eq!(drop_below(rect(2000, 0, 2600, 700), bar), None);
}

#[test]
fn workspace_cloaking_is_opt_in_without_exposing_app_or_inherited_cloaks() {
    use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_APP, DWM_CLOAKED_INHERITED};

    assert!(workspace_cloak_allowed(0, false));
    assert!(workspace_cloak_allowed(0, true));
    assert!(!workspace_cloak_allowed(DWM_CLOAKED_SHELL, false));
    assert!(workspace_cloak_allowed(DWM_CLOAKED_SHELL, true));
    for flags in [
        DWM_CLOAKED_APP,
        DWM_CLOAKED_INHERITED,
        DWM_CLOAKED_SHELL | DWM_CLOAKED_APP,
        DWM_CLOAKED_SHELL | DWM_CLOAKED_INHERITED,
        8,
    ] {
        assert!(!workspace_cloak_allowed(flags, false), "flags={flags}");
        assert!(!workspace_cloak_allowed(flags, true), "flags={flags}");
    }
}

#[test]
fn uwp_ghost_windows_are_excluded_while_live_workspace_windows_remain() {
    // Detached/closed UWP CoreWindows and shell overlay hosts are never tracked.
    assert!(is_shell_ghost_window(CORE_WINDOW_CLASS, 0, false));
    assert!(is_shell_ghost_window(
        CORE_WINDOW_CLASS,
        DWM_CLOAKED_SHELL,
        false
    ));

    // Closed/suspended/prelaunched ApplicationFrameWindows lack a hosted CoreWindow.
    assert!(is_shell_ghost_window(
        FRAME_HOST_CLASS,
        DWM_CLOAKED_SHELL,
        false
    ));

    // Live UWP apps on another virtual desktop or tiling WM still host their CoreWindow.
    assert!(!is_shell_ghost_window(
        FRAME_HOST_CLASS,
        DWM_CLOAKED_SHELL,
        true
    ));
    // Uncloaked ApplicationFrameWindows stay tracked even while attaching.
    assert!(!is_shell_ghost_window(FRAME_HOST_CLASS, 0, false));

    // Regular Win32 / Electron / browser windows on other workspaces stay tracked.
    assert!(!is_shell_ghost_window(
        "Chrome_WidgetWin_1",
        DWM_CLOAKED_SHELL,
        false
    ));
}

#[test]
fn fullscreen_geometry_should_follow_content_instead_of_maximized_style()
-> windows::core::Result<()> {
    use windows::{
        Win32::{
            Foundation::LRESULT,
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SW_SHOWNOACTIVATE,
                SWP_FRAMECHANGED, SetWindowLongW, ShowWindow, UnregisterClassW, WM_NCCALCSIZE,
                WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_POPUP,
            },
        },
        core::w,
    };

    // Qt and other custom-frame apps can retain resize/maximize styles
    // while returning the whole window as client area in full-screen mode.
    unsafe extern "system" fn frameless(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_NCCALCSIZE {
            LRESULT(0)
        } else {
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
    }
    struct Fixture(HWND);
    impl Drop for Fixture {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let class = w!("MuelleFullscreenGeometryTest");
    // Small virtual displays avoid Windows' maximum tracking-size limit
    // on test machines with smaller monitors or different DPI settings.
    const SCREEN: RECT = RECT {
        left: 0,
        top: 0,
        right: 800,
        bottom: 600,
    };
    // The test's windows stay hidden, never taking focus from the user.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let registered = RegisterClassW(&WNDCLASSW {
            hInstance: instance.into(),
            lpszClassName: class,
            lpfnWndProc: Some(frameless),
            ..Default::default()
        });
        assert_ne!(registered, 0);
        let run = || -> windows::core::Result<()> {
            for screen in [
                SCREEN,
                RECT {
                    left: -800,
                    right: 0,
                    ..SCREEN
                },
            ] {
                for style in [WS_POPUP, WS_POPUP | WS_THICKFRAME | WS_MAXIMIZE] {
                    let window = Fixture(CreateWindowExW(
                        Default::default(),
                        class,
                        w!("Fullscreen fixture"),
                        style & !WS_MAXIMIZE,
                        screen.left,
                        screen.top,
                        800,
                        600,
                        None,
                        None,
                        Some(instance.into()),
                        None,
                    )?);
                    SetWindowPos(
                        window.0,
                        None,
                        screen.left,
                        screen.top,
                        800,
                        600,
                        SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                    )?;
                    // Preserve the requested full-screen geometry rather than
                    // letting Windows maximize it to this machine's work area.
                    SetWindowLongW(window.0, GWL_STYLE, style.0 as i32);
                    let mut actual = RECT::default();
                    let mut content = RECT::default();
                    let mut origin = POINT::default();
                    GetWindowRect(window.0, &mut actual)?;
                    GetClientRect(window.0, &mut content)?;
                    let _ = ClientToScreen(window.0, &mut origin);
                    assert!(
                        fills_screen(window.0, screen),
                        "full-screen content, style {style:?}, window {actual:?}, client {content:?}, origin {origin:?}, screen {screen:?}"
                    );
                    assert!(
                        !fills_screen(
                            window.0,
                            RECT {
                                left: screen.right,
                                right: screen.right + 800,
                                ..screen
                            }
                        ),
                        "a different display must stay usable"
                    );
                    SetWindowLongW(window.0, GWL_STYLE, (style & !WS_MAXIMIZE).0 as i32);
                    SetWindowPos(
                        window.0,
                        None,
                        screen.left,
                        screen.top,
                        400,
                        300,
                        SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                    )?;
                    SetWindowLongW(window.0, GWL_STYLE, style.0 as i32);
                    assert!(
                        !fills_screen(window.0, screen),
                        "leaving full screen must restore the dock"
                    );
                    if style.0 & WS_MAXIMIZE.0 != 0 {
                        SetWindowLongW(window.0, GWL_STYLE, (style & !WS_MAXIMIZE).0 as i32);
                        SetWindowPos(
                            window.0,
                            None,
                            screen.left - 8,
                            screen.top - 8,
                            816,
                            616,
                            SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                        )?;
                        SetWindowLongW(window.0, GWL_STYLE, style.0 as i32);
                        assert!(
                            !fills_screen(window.0, screen),
                            "a normally maximized custom-frame browser must keep the dock available"
                        );
                    }
                }
                let captioned = Fixture(CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!("Captioned fixture"),
                    WS_OVERLAPPEDWINDOW,
                    screen.left,
                    screen.top,
                    800,
                    600,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )?);
                assert!(
                    !fills_screen(captioned.0, screen),
                    "a captioned screen-sized window is not full screen"
                );
            }
            // Off-screen, non-activating fixtures exercise actual Win32
            // ownership and visibility without covering the user's apps.
            let screen = RECT {
                left: -16000,
                top: -16000,
                right: -15200,
                bottom: -15400,
            };
            let owner = Fixture(CreateWindowExW(
                WS_EX_NOACTIVATE,
                class,
                w!("Fullscreen owner"),
                WS_POPUP,
                screen.left,
                screen.top,
                800,
                600,
                None,
                None,
                Some(instance.into()),
                None,
            )?);
            let controls = Fixture(CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class,
                w!("Playback controls"),
                WS_POPUP,
                screen.left,
                screen.bottom - 50,
                300,
                50,
                Some(owner.0),
                None,
                Some(instance.into()),
                None,
            )?);
            let _ = ShowWindow(owner.0, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(controls.0, SW_SHOWNOACTIVATE);
            assert!(
                fullscreen_owner_chain(controls.0, screen),
                "playback controls must preserve their owner's fullscreen state"
            );
            SetWindowPos(
                owner.0,
                None,
                screen.left,
                screen.top,
                400,
                300,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )?;
            assert!(
                !fullscreen_owner_chain(controls.0, screen),
                "leaving fullscreen must clear the owned controls too"
            );
            Ok(())
        };
        let result = run();
        let _ = UnregisterClassW(class, Some(instance.into()));
        result
    }
}

/// A window maximized on one display overflows into the next one by its
/// invisible resize border. Taken as that display's top window, it hid
/// a game left full screen there and brought the dock back over it.
#[test]
#[ignore = "requires an interactive Windows desktop; only shows a test window"]
fn resize_border_does_not_reach_into_the_next_display() -> windows::core::Result<()> {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WS_OVERLAPPEDWINDOW,
        },
        core::w,
    };

    struct Fixture(HWND);
    impl Drop for Fixture {
        fn drop(&mut self) {
            // SAFETY: The test owns this window for its entire lifetime.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    // SAFETY: The test owns the window; the queries only read it.
    unsafe {
        let window = Fixture(CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Muelle resize border test"),
            WS_OVERLAPPEDWINDOW,
            100,
            100,
            400,
            300,
            None,
            None,
            None,
            None,
        )?);
        let _ = ShowWindow(window.0, SW_SHOWNOACTIVATE);
        let mut whole = RECT::default();
        GetWindowRect(window.0, &mut whole)?;
        let Some(frame) = frame_rect(window.0) else {
            panic!("a shown window has a frame");
        };
        assert!(
            whole.right > frame.right,
            "needs an invisible resize border"
        );
        // The next display starts where the visible frame ends.
        let next = RECT {
            left: frame.right,
            top: 0,
            right: frame.right + 1000,
            bottom: 2000,
        };
        assert!(intersects(whole, next));
        assert!(!reaches_into(window.0, next));
    }
    Ok(())
}

#[test]
#[ignore = "requires an interactive Windows desktop; only moves test windows"]
fn blocking_browser_should_move_behind_both_windows_of_the_selected_app()
-> windows::core::Result<()> {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GW_HWNDNEXT, HWND_TOP, SW_SHOWNOACTIVATE,
            SetWindowLongW, ShowWindow, WS_EX_TOPMOST, WS_POPUP,
        },
        core::w,
    };

    struct Fixture(HWND);
    impl Drop for Fixture {
        fn drop(&mut self) {
            // SAFETY: The test owns this window for its entire lifetime.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let create = |x, width, browser: bool| unsafe {
        let ex = if browser {
            WS_EX_NOACTIVATE | WS_EX_TOPMOST
        } else {
            WS_EX_NOACTIVATE
        };
        let window = Fixture(CreateWindowExW(
            ex,
            w!("STATIC"),
            w!("Muelle browser ordering test"),
            WS_POPUP,
            x,
            100,
            width,
            160,
            None,
            None,
            None,
            None,
        )?);
        let _ = ShowWindow(window.0, SW_SHOWNOACTIVATE);
        if browser {
            // Mark the fixture maximized without activating it or moving
            // it out of the test's controlled geometry.
            SetWindowLongW(window.0, GWL_STYLE, (WS_POPUP | WS_MAXIMIZE).0 as i32);
        }
        windows::core::Result::Ok(window)
    };
    let left = create(100, 180, false)?;
    let right = create(280, 180, false)?;
    let browser = create(80, 400, true)?;
    let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
    unsafe {
        SetWindowPos(right.0, Some(HWND_TOP), 0, 0, 0, 0, flags)?;
        assert!(IsZoomed(browser.0).as_bool());
        assert!(GetWindowLongW(browser.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0);
    }
    let windows = [
        (&browser, "c:\\browser\\msedge.exe"),
        (&right, "terminal"),
        (&left, "terminal"),
    ]
    .map(|(window, id)| TrackedWindow {
        hwnd: window.0.0 as isize,
        app_id: id.into(),
        minimized: false,
    });
    let foreground = right.0.0 as isize;
    recover_browser_z_order_with(&windows, foreground, || left.0.0 as isize);
    assert!(unsafe { GetWindowLongW(browser.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 });
    recover_browser_z_order_with(&windows, foreground, || foreground);
    assert_eq!(unsafe { GetWindow(left.0, GW_HWNDNEXT)? }, browser.0);
    assert_eq!(
        unsafe { GetWindowLongW(browser.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 },
        0
    );
    Ok(())
}

const SCREEN: RECT = RECT {
    left: 0,
    top: 0,
    right: 1920,
    bottom: 1080,
};

#[test]
fn intersects_only_windows_that_reach_into_the_display() {
    let right_display = RECT {
        left: 1920,
        top: 0,
        right: 3840,
        bottom: 1080,
    };
    assert!(intersects(SCREEN, SCREEN));
    // Touching the shared edge is not reaching into it.
    assert!(!intersects(SCREEN, right_display));
    // A maximized window overflows its display by the resize border.
    let maximized = RECT {
        left: -8,
        top: -8,
        right: 1928,
        bottom: 1048,
    };
    assert!(intersects(maximized, right_display));
    assert!(intersects(maximized, SCREEN));
}

/// Dota 2 in borderless mode on a 2560 x 1440 display at 100 %: an SDL
/// window that keeps the title bar style, with its content 8 px left.
const GAME_SCREEN: RECT = RECT {
    left: 0,
    top: 0,
    right: 2560,
    bottom: 1440,
};
const GAME_WINDOW: RECT = RECT {
    left: -8,
    top: 0,
    right: 2568,
    bottom: 1456,
};
const GAME_CLIENT: RECT = RECT {
    left: -8,
    top: 0,
    right: 2552,
    bottom: 1440,
};
const BAR_STRIP: RECT = RECT {
    left: 0,
    top: 0,
    right: 2560,
    bottom: 28,
};

#[test]
fn client_fills_should_accept_borderless_game_content_a_border_off() {
    assert!(client_fills(GAME_CLIENT, GAME_SCREEN, 8));
}

#[test]
fn client_fills_should_reject_content_further_off_than_a_border() {
    assert!(!client_fills(GAME_CLIENT, GAME_SCREEN, 7));
}

#[test]
fn client_fills_should_reject_maximized_window_below_its_title_bar() {
    // Maximized with an auto-hidden taskbar: the frame covers the screen,
    // the content starts below a 23 px title bar.
    let client = RECT {
        left: 0,
        top: 23,
        right: 2560,
        bottom: 1440,
    };
    assert!(!client_fills(client, GAME_SCREEN, 8));
}

#[test]
fn client_fills_should_treat_negative_border_as_none() {
    assert!(client_fills(GAME_SCREEN, GAME_SCREEN, -4));
    assert!(!client_fills(GAME_CLIENT, GAME_SCREEN, -4));
}

#[test]
fn title_bar_drop_should_leave_screen_sized_window_under_the_bar() {
    assert_eq!(
        title_bar_drop(GAME_WINDOW, GAME_WINDOW, BAR_STRIP, GAME_SCREEN),
        None
    );
}

#[test]
fn title_bar_drop_should_drop_window_opened_under_the_bar() {
    let popup = RECT {
        left: 200,
        top: 10,
        right: 900,
        bottom: 700,
    };
    assert_eq!(
        title_bar_drop(popup, popup, BAR_STRIP, GAME_SCREEN),
        Some(18)
    );
}

#[test]
fn title_bar_drop_should_drop_window_as_wide_as_the_screen_but_shorter() {
    let wide = RECT {
        left: -8,
        top: 0,
        right: 2568,
        bottom: 900,
    };
    assert_eq!(title_bar_drop(wide, wide, BAR_STRIP, GAME_SCREEN), Some(28));
}

#[test]
fn covers_should_accept_window_exactly_the_size_of_the_screen() {
    assert!(covers(SCREEN, SCREEN));
}

#[test]
fn covers_should_reject_maximized_window_above_the_dock() {
    // A maximized window extends a few pixels beyond the sides and top, but
    // ends above the strip reserved by the dock.
    let maximized = RECT {
        left: -8,
        top: -8,
        right: 1928,
        bottom: 985,
    };
    assert!(!covers(maximized, SCREEN));
}

#[test]
fn normalize_id_should_lowercase_executable_paths() {
    assert_eq!(
        normalize_id("C:\\Windows\\Explorer.EXE"),
        "c:\\windows\\explorer.exe"
    );
}

#[test]
fn is_program_should_accept_only_exe_files() {
    assert!(is_program(r"C:\Program Files\App\App.EXE"));
    assert!(!is_program(
        r"C:\Program Files\LibreOffice\program\soffice.bin"
    ));
    assert!(!is_program(".exe"));
    // A name ending inside a multi-byte character is no program, never a panic.
    assert!(!is_program(r"C:\app\x€ab"));
}

#[test]
fn is_shortcut_should_accept_only_lnk_files_without_panicking_on_utf8() {
    assert!(is_shortcut(r"C:\Users\Public\Desktop\App.lnk"));
    assert!(is_shortcut(r"C:\Users\Public\Desktop\应用.LNK"));
    assert!(!is_shortcut(r"C:\Program Files\App\App.exe"));
    assert!(!is_shortcut(".lnk"));
    // A name whose byte length minus 4 lands inside a multi-byte character must never panic.
    assert!(!is_shortcut(r"C:\app\x€ab"));
    assert!(!is_shortcut("123456789…123"));
}

#[test]
fn windows_overlay_hosts_never_count_as_full_screen_apps() {
    for host in [
        r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\TextInputHost.exe",
        r"c:\windows\SystemApps\ShellExperienceHost_cw5n1h2txyewy\ShellExperienceHost.exe",
        r"C:\Windows\SystemApps\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\StartMenuExperienceHost.exe",
        r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\SearchHost.exe",
    ] {
        assert!(is_shell_overlay_host(host), "{host}");
    }
    // The lock screen does cover the desktop; and a game or player named
    // like a host, outside Windows, stays a full-screen app.
    assert!(!is_shell_overlay_host(
        r"C:\Windows\SystemApps\Microsoft.LockApp_cw5n1h2txyewy\LockApp.exe"
    ));
    assert!(!is_shell_overlay_host(r"D:\Games\SearchHost.exe"));
    assert!(!is_shell_overlay_host(
        r"C:\Program Files\Player\player.exe"
    ));
    assert!(!is_shell_overlay_host("€"));
}

#[test]
fn only_windows_lock_app_is_the_lock_screen() {
    assert!(is_lock_app(
        r"C:\Windows\SystemApps\Microsoft.LockApp_cw5n1h2txyewy\LockApp.exe"
    ));
    assert!(is_lock_app(r"c:\windows\SystemApps\x\lockapp.exe"));
    assert!(!is_lock_app(r"D:\Tools\LockApp.exe"));
    assert!(!is_lock_app(
        r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\SearchHost.exe"
    ));
    assert!(!is_lock_app("€"));
}

#[test]
fn normalize_id_should_keep_packaged_app_ids_untouched() {
    let id = "shell:AppsFolder\\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App";
    assert_eq!(normalize_id(id), id);
}

#[test]
fn only_the_file_dialog_host_of_windows_is_a_file_picker() {
    assert!(is_file_picker(r"C:\Windows\System32\PickerHost.exe"));
    assert!(!is_file_picker(r"C:\Tools\PickerHost.exe"));
    assert!(!is_file_picker(r"C:\Windows\System32\notepad.exe"));
}

#[test]
fn own_executable_matches_shell_workers_but_not_settings() {
    let own = Some(r"C:\Program Files\Muelle\muelle.exe");
    assert!(is_own_executable(
        r"c:\program files\muelle\MUELLE.EXE",
        own
    ));
    assert!(!is_own_executable(
        r"C:\Program Files\Muelle\muelle-settings.exe",
        own
    ));
    assert!(!is_own_executable(r"C:\Windows\explorer.exe", own));
    assert!(!is_own_executable(
        r"C:\Program Files\Muelle\muelle.exe",
        None
    ));
}

#[test]
fn request_close_window_posts_sc_close_and_reaches_wm_close_via_default_proc()
-> windows::core::Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::{
        Foundation::LRESULT,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
            PeekMessageW, RegisterClassW, WM_CLOSE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_POPUP,
        },
    };

    static SAW_SC_CLOSE: AtomicBool = AtomicBool::new(false);
    static SAW_WM_CLOSE: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn probe_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) == SC_CLOSE as usize {
            SAW_SC_CLOSE.store(true, Ordering::SeqCst);
        } else if msg == WM_CLOSE {
            SAW_WM_CLOSE.store(true, Ordering::SeqCst);
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let class_name = w!("MuelleCloseWindowProbe");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(probe_proc),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    for style in [WS_OVERLAPPEDWINDOW, WS_POPUP] {
        SAW_SC_CLOSE.store(false, Ordering::SeqCst);
        SAW_WM_CLOSE.store(false, Ordering::SeqCst);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("probe"),
                style,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }?;

        assert!(request_close_window(hwnd.0 as isize));

        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = DispatchMessageW(&msg);
            }
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        assert!(
            SAW_SC_CLOSE.load(Ordering::SeqCst),
            "expected WM_SYSCOMMAND(SC_CLOSE) for style {style:?}"
        );
        assert!(
            SAW_WM_CLOSE.load(Ordering::SeqCst),
            "expected DefWindowProcW to forward SC_CLOSE to WM_CLOSE for style {style:?}"
        );
    }
    assert!(!request_close_window(0));
    Ok(())
}

#[test]
fn settings_next_to_the_dock_is_not_a_system_host() -> std::io::Result<()> {
    let settings = std::env::current_exe()?.with_file_name("muelle-settings.exe");
    let id = normalize_id(&settings.to_string_lossy());
    assert!(!is_system_ui_host(&id));
    Ok(())
}

#[test]
fn shell_hosts_must_belong_to_windows() {
    let root = r"c:\windows";
    assert!(system_ui_host_under(
        r"C:\Windows\System32\OpenWith.exe",
        root
    ));
    assert!(!system_ui_host_under(
        r"C:\Windows.old\System32\OpenWith.exe",
        root
    ));
    assert!(!system_ui_host_under(r"C:\Apps\OpenWith.exe", root));
}

#[test]
fn helper_paths_require_the_expected_install_layout() {
    use std::path::Path;
    assert_eq!(
        steam_launcher_path(Path::new(r"D:\Steam\bin\cef\cef.win64\steamwebhelper.exe")).as_deref(),
        Some(Path::new(r"D:\Steam\steam.exe"))
    );
    assert!(steam_launcher_path(Path::new(r"D:\Tools\steamwebhelper.exe")).is_none());
    assert_eq!(
        squirrel_registration(Path::new(r"D:\Discord\app-1.0.0\Discord.exe")),
        Some((
            "com.squirrel.Discord.Discord".into(),
            r"D:\Discord\Discord.exe".into()
        ))
    );
    assert!(squirrel_registration(Path::new(r"D:\Discord\app-dev\Discord.exe")).is_none());
}

/// Windows keeps "restore to maximized" set on a window that was minimized
/// maximized, restored, and then made smaller. It only means something while
/// the window is minimized (issue #464). The window is fully transparent.
#[test]
fn a_window_made_smaller_flies_from_where_it_is() -> windows::core::Result<()> {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_HIDE, SW_RESTORE, SetWindowPlacement, ShowWindow,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_MINIMIZE, WS_OVERLAPPEDWINDOW,
        },
        core::w,
    };
    // SAFETY: Calls on a window this test creates and destroys. A layered
    // window shows nothing until it is given its opacity.
    unsafe {
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Genie fixture"),
            WS_OVERLAPPEDWINDOW | WS_MINIMIZE,
            120,
            90,
            600,
            400,
            None,
            None,
            None,
            None,
        )?;
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        GetWindowPlacement(window, &mut placement)?;
        placement.flags = WPF_RESTORETOMAXIMIZED;
        placement.showCmd = SW_HIDE.0 as u32;
        SetWindowPlacement(window, &placement)?;
        let _ = ShowWindow(window, SW_RESTORE);
        let maximized = IsZoomed(window).as_bool();
        let from_maximized = rect_before_minimize(window.0 as isize, None);
        let _ = ShowWindow(window, SW_RESTORE);
        GetWindowPlacement(window, &mut placement)?;
        let marked = placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0;
        let now = screen_rect(window.0 as isize);
        // What the Dock noted when it last looked is older than where it is.
        let old = RECT {
            left: 0,
            top: 0,
            right: 300,
            bottom: 300,
        };
        let flown = rect_before_minimize(window.0 as isize, Some(old));
        DestroyWindow(window)?;
        assert!(maximized, "Windows did not restore it maximized");
        assert!(marked, "Windows did not keep the mark");
        let Some((rect, false)) = now else {
            panic!("neither minimized nor maximized: {now:?}");
        };
        assert_eq!(flown, Some((rect, rect)));
        assert!(from_maximized.is_some_and(|(whole, work)| whole != work && work != rect));
    }
    Ok(())
}

#[test]
fn packaged_window_uses_its_own_registered_app_identity() {
    let claude = "shell:AppsFolder\\Claude_pzs8sxrjxfjjc!Claude";
    let artifact = "Anthropic.Claude.ArtifactApp.demo-123";

    assert_eq!(
        packaged_window_identity(claude.to_owned(), Some(artifact.to_owned()), |aumid| {
            aumid == artifact
        }),
        format!("{APPS_FOLDER}{artifact}")
    );
    // Unregistered window AUMIDs stay grouped under the package.
    assert_eq!(
        packaged_window_identity(claude.to_owned(), Some(artifact.to_owned()), |_| false),
        claude
    );
    // Same AUMID as the package (regardless of case) stays on the package
    // without asking the shell.
    assert_eq!(
        packaged_window_identity(
            claude.to_owned(),
            Some("claude_pzs8sxrjxfjjc!claude".to_owned()),
            |_| panic!("must not query shell for package's own AUMID")
        ),
        claude
    );
    // No window AUMID keeps the package identity.
    assert_eq!(
        packaged_window_identity(claude.to_owned(), None, |_| {
            panic!("must not query shell without a window AUMID")
        }),
        claude
    );
}
