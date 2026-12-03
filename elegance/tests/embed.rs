// Embedded mode without a window, a display or a GPU: a host, a UI, an update, a frame and input.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use elegance::embed::{EmbedHost, EmbedHostDesc, EmbedUiDesc};
use elegance::prelude::*;

#[test]
fn a_ui_gets_a_frame_and_takes_input() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let host = EmbedHost::new(EmbedHostDesc::new({
        let wakes = Arc::clone(&wakes);
        move || {
            wakes.fetch_add(1, Ordering::Relaxed);
        }
    }))
    .expect("host");
    let ui = host
        .ui(EmbedUiDesc { scale: 2.0, size: Some(Size::new(200.0, 100.0)), dark: true }, Text("Hello"))
        .expect("ui");

    let update = host.update();
    assert!(update.frame_needed);
    let frames = host.frame();
    assert_eq!(frames.len(), 1);
    let frame = frames[0];
    assert!(frame.is(&ui));
    assert!(frame.first);
    assert_eq!((frame.pixel_width, frame.pixel_height), (400, 200));

    let result = ui.pointer(&PointerEvent { kind: PointerEventKind::Move, ..Default::default() });
    assert_ne!(result.pointer_style, PointerStyle::Automatic);
    ui.focus(true);
    ui.key(&KeyEvent { key: Key::Tab, ..Default::default() });
    ui.text(&TextInputEvent { text: "x".into(), ..Default::default() });
    ui.scroll(&ScrollEvent::default());

    ui.set_scale(1.0);
    ui.set_size(None);
    ui.set_dark(false);
    host.update();
    let frames = host.frame();
    assert_eq!(frames.len(), 1);
    assert!(frames[0].size_changed);
    drop(ui);
    drop(host);
}
