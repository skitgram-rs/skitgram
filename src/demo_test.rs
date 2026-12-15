//! Exercise the real Slint layout and bindings without creating a native window.
use crate::{bind_ui, presentation, MainWindow};
use slint::{
    platform::{
        self,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        Platform, WindowAdapter,
    },
    ComponentHandle, Model, PhysicalSize, Rgb8Pixel, SharedPixelBuffer,
};
use std::rc::Rc;

struct Headless(Rc<MinimalSoftwareWindow>);
impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn demo_renders_and_accepts_local_messages() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    presentation::bind(&ui);
    bind_ui(&ui);
    ui.show().unwrap();
    let chat = ui.get_chat_items().row_data(0).expect("demo thread");
    ui.invoke_open_chat(chat.id, chat.title, chat.unread_count);
    let before = ui.get_message_items().row_count();
    assert!(before > 0);
    ui.invoke_send_message("Local message".into(), 0);
    let messages = ui.get_message_items();
    assert_eq!(messages.row_count(), before + 1);
    assert_eq!(messages.row_data(before).unwrap().text, "Local message");

    for (width, height) in [(1080, 800), (390, 844)] {
        ui.window().set_size(PhysicalSize::new(width, height));
        platform::update_timers_and_animations();
        window.request_redraw();
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
        assert!(window.draw_if_needed(|renderer| {
            let _ = renderer.render(pixels.make_mut_slice(), width as usize);
        }));
        let colored = pixels
            .as_slice()
            .iter()
            .filter(|p| p.b > 90 && p.b > p.r)
            .count();
        assert!(colored > 100, "empty demo at {width}x{height}");
    }
    ui.hide().unwrap();
}
