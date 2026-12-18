//! Browser input belongs to the canvas hit target. Native overlays keep their
//! clicks, and the canvas retains Tab/arrows while a form or page has focus.
use super::*;

impl View {
    pub(super) fn input(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        rect: egui::Rect,
    ) {
        if response.has_focus() {
            ctx.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: false,
                    },
                )
            });
        }
        for event in ctx.input(|i| i.events.clone()) {
            match event {
                egui::Event::PointerMoved(pos) if response.hovered() || self.buttons != 0 => {
                    self.pointer = egui::Pos2::ZERO + (pos - rect.min) / self.zoom;
                    self.mouse("mouseMoved", "none", 0, egui::Modifiers::NONE);
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } if pressed && response.hovered() && rect.contains(pos)
                    || !pressed && self.buttons != 0 =>
                {
                    let (button, mask) = match button {
                        egui::PointerButton::Primary => ("left", 1),
                        egui::PointerButton::Middle => ("middle", 4),
                        _ => continue, // Native context menus own right clicks.
                    };
                    self.pointer = egui::Pos2::ZERO + (pos - rect.min) / self.zoom;
                    if pressed {
                        self.buttons |= mask;
                        response.request_focus();
                    } else {
                        self.buttons &= !mask;
                    }
                    self.mouse(
                        if pressed {
                            "mousePressed"
                        } else {
                            "mouseReleased"
                        },
                        button,
                        if response.double_clicked() { 2 } else { 1 },
                        modifiers,
                    );
                }
                egui::Event::MouseWheel {
                    delta, modifiers, ..
                } if response.hovered() => {
                    if modifiers.command {
                        self.zoom = (self.zoom * (delta.y / 300.).exp()).clamp(0.25, 4.);
                    } else if let Some(pos) = ctx.pointer_hover_pos() {
                        self.enqueue("Input.dispatchMouseEvent", json!({"type":"mouseWheel","x":(pos.x-rect.left())/self.zoom,"y":(pos.y-rect.top())/self.zoom,"deltaX":-delta.x/self.zoom,"deltaY":-delta.y/self.zoom,"modifiers":modifiers_bits(modifiers)}));
                    }
                }
                egui::Event::WindowFocused(false) => self.release_pointer(),
                egui::Event::Copy if response.has_focus() => {
                    self.enqueue("rode.selection", json!({}))
                }
                egui::Event::Text(text) | egui::Event::Paste(text) if response.has_focus() => {
                    self.enqueue("Input.insertText", json!({"text":text}));
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } if response.has_focus() => {
                    if let Some((name, code)) = web_key(key) {
                        let text = if pressed
                            && key == Key::Enter
                            && !modifiers.ctrl
                            && !modifiers.alt
                            && !modifiers.mac_cmd
                        {
                            "\r"
                        } else {
                            ""
                        };
                        self.enqueue("Input.dispatchKeyEvent", json!({"type":if pressed{"keyDown"}else{"keyUp"},"key":name,"windowsVirtualKeyCode":code,"modifiers":modifiers_bits(modifiers),"text":text}));
                    }
                }
                _ => {}
            }
        }
    }

    fn mouse(&mut self, kind: &str, button: &str, clicks: u8, modifiers: egui::Modifiers) {
        self.enqueue("Input.dispatchMouseEvent", json!({"type":kind,"x":self.pointer.x,"y":self.pointer.y,"buttons":self.buttons,"button":button,"clickCount":clicks,"modifiers":modifiers_bits(modifiers)}));
    }

    pub(super) fn release_pointer(&mut self) {
        for (button, mask) in [("left", 1), ("middle", 4)] {
            if self.buttons & mask != 0 {
                self.buttons &= !mask;
                self.mouse("mouseReleased", button, 1, egui::Modifiers::NONE);
            }
        }
    }
}

fn modifiers_bits(modifiers: egui::Modifiers) -> u8 {
    u8::from(modifiers.alt)
        + 2 * u8::from(modifiers.ctrl)
        + 4 * u8::from(modifiers.mac_cmd)
        + 8 * u8::from(modifiers.shift)
}

fn web_key(key: Key) -> Option<(&'static str, u16)> {
    Some(match key {
        Key::A => ("a", 65),
        Key::Space => (" ", 32),
        Key::ArrowDown => ("ArrowDown", 40),
        Key::ArrowUp => ("ArrowUp", 38),
        Key::ArrowLeft => ("ArrowLeft", 37),
        Key::ArrowRight => ("ArrowRight", 39),
        Key::Home => ("Home", 36),
        Key::End => ("End", 35),
        Key::PageDown => ("PageDown", 34),
        Key::PageUp => ("PageUp", 33),
        Key::Enter => ("Enter", 13),
        Key::Tab => ("Tab", 9),
        Key::Backspace => ("Backspace", 8),
        Key::Delete => ("Delete", 46),
        Key::Escape => ("Escape", 27),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn losing_native_focus_releases_only_this_canvas_captured_buttons() {
        let mut view = View {
            buttons: 5,
            pointer: egui::pos2(12., 34.),
            ..Default::default()
        };
        view.release_pointer();
        assert_eq!(view.buttons, 0);
        assert_eq!(view.pending.len(), 2);
        let first = &view.pending[0].1;
        let last = &view.pending[1].1;
        assert_eq!(first["type"], "mouseReleased");
        assert_eq!(first["button"], "left");
        assert_eq!(first["buttons"], 4);
        assert_eq!(last["button"], "middle");
        assert_eq!(last["buttons"], 0);
        assert_eq!(last["x"], 12.);
        view.release_pointer();
        assert_eq!(view.pending.len(), 2);
    }
}
