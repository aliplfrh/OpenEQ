use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};

use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayCommand {
    Show,
    Toggle,
    Repair,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    menu: Menu,
    show: MenuItem,
    toggle: MenuItem,
    repair: MenuItem,
    quit: MenuItem,
}

impl Tray {
    pub fn new(running: bool) -> Option<Self> {
        let menu = Menu::new();
        let show = MenuItem::new("Open OpenEQ", true, None);
        let toggle = MenuItem::new(start_label(running), true, None);
        let repair = MenuItem::new("Fix microphone name", true, None);
        let quit = MenuItem::new("Quit OpenEQ", true, None);
        menu.append_items(&[
            &show,
            &toggle,
            &PredefinedMenuItem::separator(),
            &repair,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .ok()?;

        let (sender, events) = channel();
        let _ = MENU_EVENTS.set(Mutex::new(events));
        let icon_sender = sender.clone();
        let show_id = show.id().clone();
        let toggle_id = toggle.id().clone();
        let repair_id = repair.id().clone();
        let quit_id = quit.id().clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let command = if event.id == show_id {
                Some(TrayCommand::Show)
            } else if event.id == toggle_id {
                Some(TrayCommand::Toggle)
            } else if event.id == repair_id {
                Some(TrayCommand::Repair)
            } else if event.id == quit_id {
                Some(TrayCommand::Quit)
            } else {
                None
            };
            if let Some(command) = command {
                let _ = sender.send(command);
            }
        }));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if matches!(event, TrayIconEvent::DoubleClick { .. }) {
                let _ = icon_sender.send(TrayCommand::Show);
            }
        }));

        let icon = TrayIconBuilder::new()
            .with_tooltip("OpenEQ")
            .with_icon(icon()?)
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        Some(Self {
            _icon: icon,
            menu,
            show,
            toggle,
            repair,
            quit,
        })
    }

    pub fn set_running(&self, running: bool) {
        self.toggle.set_text(start_label(running));
        let _ = (&self.menu, &self.show, &self.repair, &self.quit);
    }
}

pub fn poll() -> Option<TrayCommand> {
    MENU_EVENTS
        .get()
        .and_then(|events| events.lock().ok()?.try_recv().ok())
}

static MENU_EVENTS: OnceLock<Mutex<Receiver<TrayCommand>>> = OnceLock::new();

fn start_label(running: bool) -> &'static str {
    if running {
        "Stop sending audio"
    } else {
        "Start sending audio"
    }
}

fn icon() -> Option<Icon> {
    const SIZE: u32 = 32;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = (index as u32 % SIZE) as i32 - 15;
        let y = (index as u32 / SIZE) as i32 - 15;
        let distance = (x * x + y * y) as f64;
        let inside_wave = (y as f64 * 0.18).sin().abs() * 9.0 > (x.abs() - 4) as f64;
        if distance < 190.0 && inside_wave {
            pixel.copy_from_slice(&[0x60, 0xD6, 0xB7, 0xFF]);
        }
    }
    Icon::from_rgba(pixels, SIZE, SIZE).ok()
}
