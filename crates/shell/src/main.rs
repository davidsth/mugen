//! Mugen browser — v0.1: a real window, not a placeholder.
//!
//! This is the browser-only repo. Apps live in SEPARATE repos, run as
//! their own web servers (see the mugen-demo-app repo), and are added
//! to this browser locally by IP:port — exactly like adding a local
//! web app you are developing.
//!
//! How local adding works in v0.1:
//!   cargo run -p mugen-shell -- --app 127.0.0.1:4000
//!   MUGEN_LOCAL_APP=127.0.0.1:4000 cargo run -p mugen-shell
//!
//! That registers the endpoint as a joined app: a new sidebar icon
//! appears, and the browser logs it. It does NOT yet fetch/render the
//! app's Snapshot over WebSocket — that is the immediate next step
//! (Step 5). Until then, a local app's pane shows a browser-built
//! protocol tree saying so, and the demo server can be verified
//! separately with curl (see the demo repo README). Claiming
//! otherwise would be dishonest.
//!
//! Rendering: each pane is a protocol v1 tree, laid out by
//! mugen-layout and painted by mugen-renderer into the softbuffer
//! (CPU pixels) on purpose for v0.1: no GPU shaders, no HTML/CSS/JS,
//! just a pixel buffer you own. The wgpu renderer replaces the
//! softbuffer paint later, keeping the same tree/layout ideas.
//! Clicking a Button in a pane logs the Event the shell would send
//! the app in Step 5 (idempotent event_id included).

use std::{env, num::NonZeroU32, rc::Rc};

use mugen_layout::layout;
use mugen_protocol::{
    validate_snapshot, Align, Color, EventBinding, EventKind, Insets, LayoutKind, Length, Node,
    NodeKind, Snapshot,
};
use mugen_renderer::{hit_test, paint};
use softbuffer::{Context, Surface};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop, OwnedDisplayHandle},
    window::{Window, WindowId},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tasks,
    Store,
    Atlas,
    Pulse,
    Local,
}

#[derive(Clone)]
struct JoinedApp {
    name: &'static str,
    colour: u32,
    /// Local web-server endpoint, e.g. "127.0.0.1:4000".
    /// None for the built-in demo panes.
    endpoint: Option<String>,
    /// The protocol tree rendered in this app's pane. Built-in demo
    /// trees for now; Step 5 replaces the Local tree with the
    /// Snapshot sent by that app's server.
    tree: Node,
}

fn rgb(r: u32, g: u32, b: u32) -> u32 {
    (r << 16) | (g << 8) | b
}

fn c(hex: u32) -> Color {
    Color {
        r: ((hex >> 16) & 0xff) as u8,
        g: ((hex >> 8) & 0xff) as u8,
        b: (hex & 0xff) as u8,
        a: 255,
    }
}

struct Frame<'a> {
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
}

impl Frame<'_> {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, colour: u32) {
        let x_end = x.saturating_add(width).min(self.width);
        let y_end = y.saturating_add(height).min(self.height);
        for py in y..y_end {
            for px in x..x_end {
                self.pixels[py * self.width + px] = colour;
            }
        }
    }
}

// --- Built-in demo trees (protocol v1) ---

fn column(id: u64, gap: f32, pad: f32) -> Node {
    let mut n = Node::new(id, NodeKind::Box);
    n.layout.kind = LayoutKind::Column;
    n.layout.gap = gap;
    n.layout.padding = Insets {
        top: pad,
        right: pad,
        bottom: pad,
        left: pad,
    };
    n.layout.width = Length::Fill;
    n.layout.height = Length::Fill;
    n
}

fn row(id: u64, gap: f32) -> Node {
    let mut n = Node::new(id, NodeKind::Box);
    n.layout.kind = LayoutKind::Row;
    n.layout.gap = gap;
    n
}

fn button(id: u64, label: &str, handler: &str) -> Node {
    let mut n = Node::new(id, NodeKind::Button);
    n.text = label.to_string();
    n.layout.height = Length::Px(36.0);
    n.events.push(EventBinding {
        event: EventKind::Click,
        handler: handler.to_string(),
    });
    n
}

fn card(id: u64, height: f32, bg: u32, border: Option<u32>) -> Node {
    let mut n = Node::new(id, NodeKind::Box);
    n.layout.height = Length::Px(height);
    n.layout.grow = 1.0;
    n.style.background = Some(c(bg));
    n.style.border = border.map(c);
    n
}

fn validated(tree: Node) -> Node {
    let snap = Snapshot {
        version: 1,
        root: tree.clone(),
    };
    match validate_snapshot(&snap) {
        Ok(()) => tree,
        Err(e) => {
            eprintln!("Mugen: built-in demo tree failed validation: {e:?}");
            Node::new(1, NodeKind::Box)
        }
    }
}

fn demo_tree(kind: Kind, endpoint: Option<&str>) -> Node {
    let tree = match kind {
        Kind::Tasks => {
            let mut root = column(1, 12.0, 16.0);
            root.children.push(Node::text(2, "Tasks"));
            let mut input = Node::new(3, NodeKind::Input);
            input.layout.height = Length::Px(36.0);
            input.props.placeholder = Some("New task".to_string());
            input.props.accessible_label = Some("New task name".to_string());
            input.events.push(EventBinding {
                event: EventKind::Change,
                handler: "tasks.draft".to_string(),
            });
            root.children.push(input);
            let mut add = button(4, "Add", "tasks.add");
            add.layout.width = Length::Px(120.0);
            // Row wrapper: a Column stretches children to full width,
            // so fixed-width buttons sit in a Row to keep their size.
            let mut add_row = row(5, 0.0);
            add_row.children.push(add);
            root.children.push(add_row);
            for (i, label) in ["Buy milk", "Ship Mugen v0.1", "Water the plants"]
                .iter()
                .enumerate()
            {
                let base = 10 + (i as u64) * 10;
                let mut r = row(base, 8.0);
                r.layout.align = Align::Center;
                r.layout.height = Length::Px(28.0);
                let mut check = Node::new(base + 1, NodeKind::Box);
                check.layout.width = Length::Px(20.0);
                check.layout.height = Length::Px(20.0);
                check.style.background = Some(c(0x2563eb));
                r.children.push(check);
                r.children.push(Node::text(base + 2, *label));
                root.children.push(r);
            }
            root
        }
        Kind::Store => {
            let mut root = column(1, 12.0, 16.0);
            root.children.push(Node::text(2, "Store"));
            let mut top = row(10, 12.0);
            for i in 0..3 {
                top.children.push(card(11 + i, 140.0, 0x059669, None));
            }
            root.children.push(top);
            let mut bottom = row(20, 12.0);
            for i in 0..3 {
                bottom
                    .children
                    .push(card(21 + i, 80.0, 0xffffff, Some(0x9ca3af)));
            }
            root.children.push(bottom);
            root
        }
        Kind::Atlas => {
            let mut root = column(1, 12.0, 16.0);
            root.children.push(Node::text(2, "Atlas"));
            let mut tabs = row(10, 8.0);
            for (i, (label, handler)) in [
                ("News", "atlas.news"),
                ("Maps", "atlas.maps"),
                ("Docs", "atlas.docs"),
            ]
            .iter()
            .enumerate()
            {
                let mut b = button(11 + i as u64, label, handler);
                b.layout.grow = 1.0;
                if i == 1 {
                    b.style.background = Some(c(0x7c3aed));
                }
                tabs.children.push(b);
            }
            root.children.push(tabs);
            for (i, label) in ["Headline one", "Headline two", "Headline three"]
                .iter()
                .enumerate()
            {
                let base = 20 + (i as u64) * 10;
                let mut item = card(base, 48.0, 0xffffff, Some(0x9ca3af));
                item.layout.grow = 0.0;
                item.layout.kind = LayoutKind::Column;
                item.layout.padding = Insets {
                    top: 12.0,
                    right: 12.0,
                    bottom: 12.0,
                    left: 12.0,
                };
                item.children.push(Node::text(base + 1, *label));
                root.children.push(item);
            }
            root
        }
        Kind::Pulse => {
            let mut root = column(1, 12.0, 16.0);
            root.children.push(Node::text(2, "Pulse"));
            for (i, (title, body)) in [
                ("Morning brief", "3 updates since yesterday"),
                ("Release watch", "Mugen v0.1 is in progress"),
                ("Local apps", "1 endpoint registered"),
            ]
            .iter()
            .enumerate()
            {
                let base = 10 + (i as u64) * 10;
                let mut item = card(base, 96.0, 0xffffff, Some(0x9ca3af));
                item.layout.grow = 0.0;
                item.layout.kind = LayoutKind::Column;
                item.layout.gap = 6.0;
                item.layout.padding = Insets {
                    top: 12.0,
                    right: 12.0,
                    bottom: 12.0,
                    left: 12.0,
                };
                item.children.push(Node::text(base + 1, *title));
                item.children.push(Node::text(base + 2, *body));
                root.children.push(item);
            }
            root
        }
        Kind::Local => {
            let mut root = column(1, 12.0, 16.0);
            root.children.push(Node::text(2, "Local app"));
            root.children
                .push(Node::text(3, endpoint.unwrap_or("127.0.0.1:4000")));
            root.children
                .push(Node::text(4, "Step 5 renders this app over WebSocket"));
            let mut reconnect = button(5, "Reconnect", "local.reconnect");
            reconnect.layout.width = Length::Px(160.0);
            let mut reconnect_row = row(6, 0.0);
            reconnect_row.children.push(reconnect);
            root.children.push(reconnect_row);
            root
        }
    };
    validated(tree)
}

fn find_handler(node: &Node, target: u64) -> Option<String> {
    if node.id == target {
        return node
            .events
            .iter()
            .find(|e| e.event == EventKind::Click)
            .map(|e| e.handler.clone());
    }
    node.children.iter().find_map(|ch| find_handler(ch, target))
}

/// Parse local apps from `--app <host:port>`, `--app=<host:port>`,
/// and the MUGEN_LOCAL_APP env var. Accepts "127.0.0.1:4000",
/// "localhost:4000", or a full "http://127.0.0.1:4000" (scheme stripped).
fn local_apps_from_args() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(v) = env::var("MUGEN_LOCAL_APP") {
        if !v.trim().is_empty() {
            out.push(v.trim().to_string());
        }
    }
    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--app" {
            if let Some(v) = args.get(i + 1) {
                out.push(v.clone());
                i += 2;
                continue;
            }
        } else if let Some(v) = args[i].strip_prefix("--app=") {
            out.push(v.to_string());
        }
        i += 1;
    }
    out.into_iter()
        .map(|v| {
            v.trim()
                .trim_start_matches("http://")
                .trim_start_matches("https://")
                .trim_end_matches('/')
                .to_string()
        })
        .filter(|v| !v.is_empty())
        .collect()
}

fn built_in_apps() -> Vec<JoinedApp> {
    vec![
        JoinedApp {
            name: "Tasks",
            colour: 0x2563eb,
            endpoint: None,
            tree: demo_tree(Kind::Tasks, None),
        },
        JoinedApp {
            name: "Store",
            colour: 0x059669,
            endpoint: None,
            tree: demo_tree(Kind::Store, None),
        },
        JoinedApp {
            name: "Atlas",
            colour: 0x7c3aed,
            endpoint: None,
            tree: demo_tree(Kind::Atlas, None),
        },
        JoinedApp {
            name: "Pulse",
            colour: 0xe11d48,
            endpoint: None,
            tree: demo_tree(Kind::Pulse, None),
        },
    ]
}

struct App {
    context: Context<OwnedDisplayHandle>,
    window: Option<Rc<Window>>,
    surface: Option<Surface<OwnedDisplayHandle, Rc<Window>>>,
    apps: Vec<JoinedApp>,
    selected: usize,
    mouse_x: f64,
    mouse_y: f64,
    next_event_id: u64,
}

impl App {
    fn draw(&mut self) {
        let Some(window) = &self.window else { return };
        let Some(surface) = &mut self.surface else {
            return;
        };
        let Some(active) = self.apps.get(self.selected).cloned() else {
            return;
        };

        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        surface
            .resize(
                NonZeroU32::new(size.width).unwrap(),
                NonZeroU32::new(size.height).unwrap(),
            )
            .unwrap();

        let mut buffer = surface.buffer_mut().unwrap();
        let w = buffer.width().get() as usize;
        let h = buffer.height().get() as usize;
        let scale = window.scale_factor();
        let s = |v: f32| (v * scale as f32) as usize;

        let bg = rgb(0xf3, 0xf4, 0xf6);
        let sidebar_w = s(72.0);
        let header_h = s(56.0);
        let content_top = header_h + s(4.0);
        for px in buffer.iter_mut() {
            *px = bg;
        }
        {
            let mut frame = Frame {
                pixels: &mut buffer,
                width: w,
                height: h,
            };
            frame.fill_rect(0, 0, sidebar_w, h, rgb(0x11, 0x18, 0x27));

            let icon = s(48.0);
            let gap = s(12.0);
            let pad = s(12.0);
            for (i, app) in self.apps.iter().enumerate() {
                let y = pad + i * (icon + gap);
                if y + icon > h {
                    break;
                }
                if i == self.selected {
                    frame.fill_rect(
                        pad - s(3.0),
                        y - s(3.0),
                        icon + s(6.0),
                        icon + s(6.0),
                        rgb(0xff, 0xff, 0xff),
                    );
                }
                frame.fill_rect(pad, y, icon, icon, app.colour);
            }

            let main_x = sidebar_w;
            let main_w = w.saturating_sub(main_x);
            frame.fill_rect(main_x, 0, main_w, header_h, rgb(0xff, 0xff, 0xff));
            frame.fill_rect(main_x, header_h, main_w, s(4.0), active.colour);
        }

        // Pane content: lay out the active app's protocol tree into
        // the content rect and paint it. Step 5 feeds this from the
        // app server's Snapshot instead of a built-in demo tree.
        let main_x = sidebar_w;
        let main_w = w.saturating_sub(main_x);
        let logical_w = main_w as f32 / scale as f32;
        let logical_h = h.saturating_sub(content_top) as f32 / scale as f32;
        let laid = layout(&active.tree, logical_w, logical_h);
        paint(
            &active.tree,
            &laid,
            &mut buffer,
            w,
            h,
            main_x,
            content_top,
            scale as f32,
        );

        buffer.present().unwrap();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window = Rc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("Mugen")
                        .with_inner_size(LogicalSize::new(960, 640)),
                )
                .unwrap(),
        );
        let surface = Surface::new(&self.context, window.clone()).unwrap();
        self.window = Some(window);
        self.surface = Some(surface);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_x = position.x;
                self.mouse_y = position.y;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(window) = &self.window {
                    let scale = window.scale_factor();
                    let s = |v: f64| v * scale;
                    if self.mouse_x < s(72.0) {
                        let y = self.mouse_y - s(12.0);
                        let step = s(60.0);
                        if y >= 0.0 {
                            let idx = (y / step) as usize;
                            if idx < self.apps.len() {
                                self.selected = idx;
                                if let Some(app) = self.apps.get(idx) {
                                    match &app.endpoint {
                                        Some(ep) => println!(
                                            "Mugen: switched to local app {} at {}",
                                            app.name, ep
                                        ),
                                        None => println!(
                                            "Mugen: switched to {} (built-in demo pane)",
                                            app.name
                                        ),
                                    }
                                }
                                window.request_redraw();
                            }
                        }
                    } else {
                        // Content click: hit-test the active tree and
                        // log the Event Step 5 will send to the app.
                        let content_top = s(60.0); // header 56 + accent 4
                        if self.mouse_y >= content_top {
                            let lx = ((self.mouse_x - s(72.0)) / scale) as f32;
                            let ly = ((self.mouse_y - content_top) / scale) as f32;
                            let hit = self.apps.get(self.selected).and_then(|app| {
                                let size = window.inner_size();
                                let lw = ((size.width as f64 - s(72.0)) / scale) as f32;
                                let lh = ((size.height as f64 - content_top) / scale) as f32;
                                let laid = layout(&app.tree, lw, lh);
                                hit_test(&app.tree, &laid, lx, ly).map(|node_id| {
                                    let handler = find_handler(&app.tree, node_id)
                                        .unwrap_or_else(|| "(no handler)".to_string());
                                    (node_id, handler)
                                })
                            });
                            if let Some((node_id, handler)) = hit {
                                let event_id = self.next_event_id;
                                self.next_event_id += 1;
                                println!(
                                    "Mugen: event Click node {} handler {} (event_id {}; Step 5 sends this to the app over WebSocket)",
                                    node_id, handler, event_id
                                );
                            }
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) => {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let mut apps = built_in_apps();
    for endpoint in local_apps_from_args() {
        println!("Mugen: added local app at {}", endpoint);
        println!("Mugen:   manifest: http://{}/manifest", endpoint);
        println!("Mugen:   websocket: ws://{}/ws", endpoint);
        println!("Mugen:   (v0.1 registers the endpoint; Snapshot rendering over WebSocket is the next step.)");
        apps.push(JoinedApp {
            name: "Local",
            colour: 0x0ea5e9,
            tree: demo_tree(Kind::Local, Some(&endpoint)),
            endpoint: Some(endpoint),
        });
    }

    println!("Mugen browser starting.");
    println!("Joined apps:");
    for app in &apps {
        match &app.endpoint {
            Some(ep) => println!("  - {} at {}", app.name, ep),
            None => println!("  - {} (built-in demo pane)", app.name),
        }
    }
    println!("Tip: cargo run -p mugen-shell -- --app 127.0.0.1:4000");

    let event_loop = EventLoop::new().unwrap();
    let context = Context::new(event_loop.owned_display_handle()).unwrap();
    let mut app = App {
        context,
        window: None,
        surface: None,
        apps,
        selected: 0,
        mouse_x: 0.0,
        mouse_y: 0.0,
        next_event_id: 1,
    };
    event_loop.run_app(&mut app).unwrap();
}
