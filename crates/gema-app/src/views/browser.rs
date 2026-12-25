//! Built-in AI-integrated Browser views:
//! 1. `view_browser_profiles_screen`: Host-like Workspace catalog of persistent Browser Profiles.
//! 2. `view_browser_tab`: Top-level zero-flicker GPU-allocated CDP viewport + HTTP Reader + AI Inspector.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gema_browser::{BrowserCursor, BrowserMouseButton};
use gema_core::domain::{BrowserProfile, HostsViewPref, PortForwardType};
use iced::keyboard;
use iced::mouse;
use iced::wgpu;
use iced::widget::shader::{Action, Pipeline, Primitive, Program, Viewport};
use iced::widget::{
    button, column, container, mouse_area, row, space, text, text_input, Column, Row, Shader,
};
use iced::{Alignment, Background, Border, Color, Element, Event, Font, Length, Rectangle};

use crate::icons;
use crate::state::{
    BrowserEngineMode, BrowserFrameData, BrowserInspectorTab, BrowserState, BrowserSurfaceMsg,
    BrowserTabState, ContextMenuItem, GemaApp, Message,
};
use crate::theme::Palette;
use crate::views::{
    clipped_col, modern_scrollable, responsive_grid, screen_toolbar, search_input_box,
    section_heading, toolbar_icon_btn, truncate_visual_width, FONT_MEDIUM, FONT_SEMIBOLD,
    SIDEBAR_WIDTH,
};

const MOUSE_MOVE_INTERVAL_HOVER: Duration = Duration::from_millis(16);
const MOUSE_MOVE_INTERVAL_DRAG: Duration = Duration::from_millis(12);
const MAX_CACHED_BROWSER_TEXTURES: usize = 16;

pub(crate) fn browser_cursor_to_interaction(cursor: BrowserCursor) -> mouse::Interaction {
    match cursor {
        BrowserCursor::Default => mouse::Interaction::Idle,
        BrowserCursor::Pointer => mouse::Interaction::Pointer,
        BrowserCursor::Text => mouse::Interaction::Text,
        BrowserCursor::Crosshair => mouse::Interaction::Crosshair,
        BrowserCursor::Move => mouse::Interaction::Move,
        BrowserCursor::Grab => mouse::Interaction::Grab,
        BrowserCursor::Grabbing => mouse::Interaction::Grabbing,
        BrowserCursor::NotAllowed => mouse::Interaction::NotAllowed,
        BrowserCursor::Progress => mouse::Interaction::Progress,
        BrowserCursor::ResizeHorizontal => mouse::Interaction::ResizingHorizontally,
        BrowserCursor::ResizeVertical => mouse::Interaction::ResizingVertically,
        BrowserCursor::ResizeNesw => mouse::Interaction::ResizingDiagonallyUp,
        BrowserCursor::ResizeNwse => mouse::Interaction::ResizingDiagonallyDown,
        BrowserCursor::ZoomIn => mouse::Interaction::ZoomIn,
        BrowserCursor::ZoomOut => mouse::Interaction::ZoomOut,
    }
}

pub(crate) fn should_emit_mouse_move(
    last_pos: Option<(f32, f32)>,
    last_sent: Option<Instant>,
    now: Instant,
    pos: (f32, f32),
    is_dragging: bool,
) -> bool {
    let min_delta = if is_dragging { 1.0 } else { 2.0 };
    if let Some((lx, ly)) = last_pos {
        if (pos.0 - lx).abs() < min_delta && (pos.1 - ly).abs() < min_delta {
            return false;
        }
    }
    let min_interval = if is_dragging {
        MOUSE_MOVE_INTERVAL_DRAG
    } else {
        MOUSE_MOVE_INTERVAL_HOVER
    };
    last_sent.is_none_or(|t| now.saturating_duration_since(t) >= min_interval)
}

fn contain_fit_rect(
    bounds_w: f32,
    bounds_h: f32,
    frame_w: u32,
    frame_h: u32,
) -> (f32, f32, f32, f32) {
    let fw = frame_w.max(1) as f32;
    let fh = frame_h.max(1) as f32;
    let scale = (bounds_w / fw).min(bounds_h / fh).max(0.001);
    let render_w = fw * scale;
    let render_h = fh * scale;
    let offset_x = (bounds_w - render_w) * 0.5;
    let offset_y = (bounds_h - render_h) * 0.5;
    (offset_x, offset_y, render_w, render_h)
}

const BROWSER_VIEWPORT_WGSL: &str = r#"
struct Uniforms {
    scale: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(1) @binding(0) var frame_tex: texture_2d<f32>;
@group(1) @binding(1) var frame_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
    );
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
    );
    var out: VsOut;
    let p = positions[idx];
    out.pos = vec4<f32>(p.x * uniforms.scale.x, p.y * uniforms.scale.y, 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(frame_tex, frame_sampler, in.uv);
}
"#;

struct TabTextureEntry {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    last_seq: u64,
    last_used: u64,
}

pub struct BrowserViewportPipeline {
    render_pipeline: wgpu::RenderPipeline,
    uniform_bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    texture_format: wgpu::TextureFormat,
    textures: HashMap<u64, TabTextureEntry>,
    use_counter: u64,
    active_tab_id: u64,
}

impl Pipeline for BrowserViewportPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let texture_format = if format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gema browser viewport uniform layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gema browser viewport texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gema browser viewport uniforms"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gema browser viewport uniform bg"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gema browser viewport sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gema browser viewport shader"),
            source: wgpu::ShaderSource::Wgsl(BROWSER_VIEWPORT_WGSL.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gema browser viewport pipeline layout"),
            bind_group_layouts: &[&uniform_layout, &texture_layout],
            push_constant_ranges: &[],
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gema browser viewport pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        Self {
            render_pipeline,
            uniform_bind_group,
            uniform_buffer,
            texture_layout,
            sampler,
            texture_format,
            textures: HashMap::new(),
            use_counter: 0,
            active_tab_id: 0,
        }
    }

    fn trim(&mut self) {
        while self.textures.len() > MAX_CACHED_BROWSER_TEXTURES {
            if let Some((&oldest_id, _)) = self
                .textures
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
            {
                self.textures.remove(&oldest_id);
            } else {
                break;
            }
        }
    }
}

#[derive(Debug)]
struct BrowserViewportPrimitive {
    tab_id: u64,
    frame: Option<BrowserFrameData>,
}

impl Primitive for BrowserViewportPrimitive {
    type Pipeline = BrowserViewportPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        pipeline.active_tab_id = self.tab_id;
        let Some(ref frame) = self.frame else {
            return;
        };
        let expected_len = (frame.width as usize)
            .saturating_mul(frame.height as usize)
            .saturating_mul(4);
        if frame.width == 0 || frame.height == 0 || frame.rgba.len() < expected_len {
            return;
        }

        let (_, _, render_w, render_h) = contain_fit_rect(
            bounds.width.max(1.0),
            bounds.height.max(1.0),
            frame.width,
            frame.height,
        );
        let sx = (render_w / bounds.width.max(1.0)).clamp(0.001, 1.0);
        let sy = (render_h / bounds.height.max(1.0)).clamp(0.001, 1.0);
        let uniform_bytes: [u8; 16] = {
            let mut b = [0u8; 16];
            b[0..4].copy_from_slice(&sx.to_ne_bytes());
            b[4..8].copy_from_slice(&sy.to_ne_bytes());
            b
        };
        queue.write_buffer(&pipeline.uniform_buffer, 0, &uniform_bytes);

        pipeline.use_counter = pipeline.use_counter.wrapping_add(1);
        let use_counter = pipeline.use_counter;

        let needs_recreate = pipeline
            .textures
            .get(&self.tab_id)
            .is_none_or(|e| e.width != frame.width || e.height != frame.height);

        if needs_recreate {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("gema browser tab frame texture"),
                size: wgpu::Extent3d {
                    width: frame.width,
                    height: frame.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: pipeline.texture_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gema browser tab frame bg"),
                layout: &pipeline.texture_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
                    },
                ],
            });
            pipeline.textures.insert(
                self.tab_id,
                TabTextureEntry {
                    texture,
                    bind_group,
                    width: frame.width,
                    height: frame.height,
                    last_seq: u64::MAX,
                    last_used: use_counter,
                },
            );
        }

        if let Some(entry) = pipeline.textures.get_mut(&self.tab_id) {
            entry.last_used = use_counter;
            if entry.last_seq != frame.seq {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &entry.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &frame.rgba[..expected_len],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(frame.width * 4),
                        rows_per_image: Some(frame.height),
                    },
                    wgpu::Extent3d {
                        width: frame.width,
                        height: frame.height,
                        depth_or_array_layers: 1,
                    },
                );
                entry.last_seq = frame.seq;
            }
        }
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(entry) = pipeline.textures.get(&self.tab_id) else {
            return true;
        };
        render_pass.set_pipeline(&pipeline.render_pipeline);
        render_pass.set_bind_group(0, &pipeline.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &entry.bind_group, &[]);
        render_pass.draw(0..6, 0..1);
        true
    }
}

#[derive(Debug, Default)]
struct BrowserSurfaceState {
    last_tab_id: Option<u64>,
    last_size: Option<(u32, u32)>,
    last_mouse_pos: Option<(f32, f32)>,
    last_mouse_sent: Option<Instant>,
    pressed_buttons: u32,
    modifiers: keyboard::Modifiers,
    last_click_time: Option<Instant>,
    last_click_pos: Option<(f32, f32)>,
    last_click_button: Option<BrowserMouseButton>,
    click_count: u32,
}

struct BrowserViewportShader {
    tab_id: u64,
    frame_size: (u32, u32),
    frame: Option<BrowserFrameData>,
    cursor: BrowserCursor,
    focused: bool,
}

impl BrowserViewportShader {
    fn map_local_point(&self, bounds: Rectangle, local_x: f32, local_y: f32) -> (f32, f32) {
        let fw = self.frame_size.0.max(1) as f32;
        let fh = self.frame_size.1.max(1) as f32;
        let (offset_x, offset_y, render_w, render_h) = contain_fit_rect(
            bounds.width,
            bounds.height,
            self.frame_size.0,
            self.frame_size.1,
        );
        let scale_x = (render_w / fw).max(0.001);
        let scale_y = (render_h / fh).max(0.001);
        let x = ((local_x - offset_x) / scale_x).clamp(0.0, fw);
        let y = ((local_y - offset_y) / scale_y).clamp(0.0, fh);
        (x, y)
    }

    fn map_point(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<(f32, f32)> {
        let pos = cursor.position_in(bounds)?;
        Some(self.map_local_point(bounds, pos.x, pos.y))
    }

    fn map_point_clamped(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<(f32, f32)> {
        let pos = cursor.position()?;
        let clamped_x = pos.x.clamp(bounds.x, bounds.x + bounds.width) - bounds.x;
        let clamped_y = pos.y.clamp(bounds.y, bounds.y + bounds.height) - bounds.y;
        Some(self.map_local_point(bounds, clamped_x, clamped_y))
    }
}

pub(crate) fn modifiers_to_cdp_bits(modifiers: keyboard::Modifiers) -> u32 {
    let mut bits = 0u32;
    if modifiers.alt() {
        bits |= 1;
    }
    if modifiers.control() {
        bits |= 2;
    }
    if modifiers.logo() {
        bits |= 4;
    }
    if modifiers.shift() {
        bits |= 8;
    }
    bits
}

pub(crate) fn normalize_wheel_delta(delta: mouse::ScrollDelta, shift: bool) -> (f32, f32) {
    let (dx, mut dy) = match delta {
        mouse::ScrollDelta::Lines { x, y } => (
            (-x * 120.0).clamp(-480.0, 480.0),
            (-y * 120.0).clamp(-480.0, 480.0),
        ),
        mouse::ScrollDelta::Pixels { x, y } => {
            let (sx, sy) = if cfg!(target_os = "linux") {
                let discrete_detent =
                    x == 0.0 && (10.0..=40.0).contains(&y.abs()) && (y.abs() % 5.0).abs() < 0.05;
                if discrete_detent {
                    (3.0, 8.0)
                } else {
                    (3.0, 3.0)
                }
            } else {
                (1.5, 1.5)
            };
            (
                (-x * sx).clamp(-480.0, 480.0),
                (-y * sy).clamp(-480.0, 480.0),
            )
        }
    };
    if shift && dx == 0.0 && dy != 0.0 {
        let h = dy;
        dy = 0.0;
        return (h, dy);
    }
    (dx, dy)
}

impl Program<Message> for BrowserViewportShader {
    type State = BrowserSurfaceState;
    type Primitive = BrowserViewportPrimitive;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        if state.last_tab_id != Some(self.tab_id) {
            state.last_tab_id = Some(self.tab_id);
            state.last_size = None;
            state.last_mouse_pos = None;
            state.last_mouse_sent = None;
            state.pressed_buttons = 0;
            state.last_click_time = None;
            state.last_click_pos = None;
            state.last_click_button = None;
            state.click_count = 0;
        }

        if bounds.width > 10.0 && bounds.height > 10.0 {
            let size = (
                bounds.width.round().clamp(360.0, 1920.0) as u32,
                bounds.height.round().clamp(240.0, 1200.0) as u32,
            );
            if state
                .last_size
                .is_none_or(|(lw, lh)| lw.abs_diff(size.0) >= 8 || lh.abs_diff(size.1) >= 8)
            {
                state.last_size = Some(size);
                return Some(Action::publish(Message::BrowserSurface(
                    BrowserSurfaceMsg::Resize(size.0, size.1),
                )));
            }
        }

        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
                state.modifiers = *m;
                None
            }
            Event::Mouse(me) => match me {
                mouse::Event::CursorMoved { .. } => {
                    let is_dragging = state.pressed_buttons != 0;
                    let (x, y) = if is_dragging {
                        self.map_point_clamped(bounds, cursor)?
                    } else {
                        self.map_point(bounds, cursor)?
                    };
                    let now = Instant::now();
                    if !should_emit_mouse_move(
                        state.last_mouse_pos,
                        state.last_mouse_sent,
                        now,
                        (x, y),
                        is_dragging,
                    ) {
                        return None;
                    }
                    state.last_mouse_pos = Some((x, y));
                    state.last_mouse_sent = Some(now);
                    Some(Action::publish(Message::BrowserSurface(
                        BrowserSurfaceMsg::Move {
                            x,
                            y,
                            buttons: state.pressed_buttons,
                            modifiers: modifiers_to_cdp_bits(state.modifiers),
                        },
                    )))
                }
                mouse::Event::ButtonPressed(btn) => {
                    let (x, y) = self.map_point(bounds, cursor)?;
                    let mapped = map_mouse_button(*btn);
                    state.pressed_buttons |= mapped.as_cdp_bit();

                    let now = Instant::now();
                    let same_spot = state
                        .last_click_pos
                        .is_some_and(|(lx, ly)| (x - lx).abs() <= 6.0 && (y - ly).abs() <= 6.0);
                    let within_window = state
                        .last_click_time
                        .is_some_and(|t| now.duration_since(t).as_millis() <= 450);
                    if state.last_click_button == Some(mapped) && same_spot && within_window {
                        state.click_count = (state.click_count % 3) + 1;
                    } else {
                        state.click_count = 1;
                    }
                    state.last_click_time = Some(now);
                    state.last_click_pos = Some((x, y));
                    state.last_click_button = Some(mapped);
                    state.last_mouse_pos = Some((x, y));
                    state.last_mouse_sent = Some(now);

                    Some(
                        Action::publish(Message::BrowserSurface(BrowserSurfaceMsg::Press {
                            x,
                            y,
                            button: mapped,
                            buttons: state.pressed_buttons,
                            click_count: state.click_count,
                            modifiers: modifiers_to_cdp_bits(state.modifiers),
                        }))
                        .and_capture(),
                    )
                }
                mouse::Event::ButtonReleased(btn) => {
                    let mapped = map_mouse_button(*btn);
                    let was_pressed = (state.pressed_buttons & mapped.as_cdp_bit()) != 0;
                    state.pressed_buttons &= !mapped.as_cdp_bit();
                    let (x, y) = if was_pressed {
                        self.map_point_clamped(bounds, cursor)?
                    } else {
                        self.map_point(bounds, cursor)?
                    };
                    state.last_mouse_pos = Some((x, y));
                    state.last_mouse_sent = Some(Instant::now());
                    Some(
                        Action::publish(Message::BrowserSurface(BrowserSurfaceMsg::Release {
                            x,
                            y,
                            button: mapped,
                            buttons: state.pressed_buttons,
                            click_count: state.click_count.max(1),
                            modifiers: modifiers_to_cdp_bits(state.modifiers),
                        }))
                        .and_capture(),
                    )
                }
                mouse::Event::WheelScrolled { delta } => {
                    let (x, y) = self.map_point(bounds, cursor)?;
                    let (dx, dy) = normalize_wheel_delta(*delta, state.modifiers.shift());
                    Some(
                        Action::publish(Message::BrowserSurface(BrowserSurfaceMsg::Wheel {
                            x,
                            y,
                            delta_x: dx,
                            delta_y: dy,
                            modifiers: modifiers_to_cdp_bits(state.modifiers),
                        }))
                        .and_capture(),
                    )
                }
                _ => None,
            },
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                location,
                text,
                ..
            }) if self.focused => {
                state.modifiers = *modifiers;
                let primary_mod = if cfg!(target_os = "macos") {
                    modifiers.logo()
                } else {
                    modifiers.control()
                };
                if primary_mod && !modifiers.alt() && !modifiers.shift() {
                    if let keyboard::Key::Character(c) = key.as_ref() {
                        if c.eq_ignore_ascii_case("c") {
                            return Some(
                                Action::publish(Message::BrowserCopySelection).and_capture(),
                            );
                        }
                        if c.eq_ignore_ascii_case("x") {
                            return Some(
                                Action::publish(Message::BrowserCutSelection).and_capture(),
                            );
                        }
                        if c.eq_ignore_ascii_case("v") {
                            return Some(
                                Action::publish(Message::BrowserPasteClipboard).and_capture(),
                            );
                        }
                        if c.eq_ignore_ascii_case("a") {
                            return Some(Action::publish(Message::BrowserSelectAll).and_capture());
                        }
                        if c.eq_ignore_ascii_case("r") {
                            return Some(Action::publish(Message::BrowserReload).and_capture());
                        }
                    }
                }
                if primary_mod && !modifiers.alt() {
                    if let keyboard::Key::Character(c) = key.as_ref() {
                        let cmd = if c.eq_ignore_ascii_case("z") {
                            Some(if modifiers.shift() { "redo" } else { "undo" })
                        } else if !cfg!(target_os = "macos")
                            && !modifiers.shift()
                            && c.eq_ignore_ascii_case("y")
                        {
                            Some("redo")
                        } else {
                            None
                        };
                        if let Some(edit_cmd) = cmd {
                            let (key_str, code_str, vk, _) = map_keyboard_to_cdp_full(
                                key,
                                modified_key,
                                *location,
                                None,
                                *modifiers,
                            );
                            return Some(
                                Action::publish(Message::BrowserSurface(BrowserSurfaceMsg::Key {
                                    key: key_str,
                                    code: code_str,
                                    text: None,
                                    windows_vk: vk,
                                    modifiers: modifiers_to_cdp_bits(*modifiers),
                                    commands: vec![edit_cmd.to_string()],
                                }))
                                .and_capture(),
                            );
                        }
                    }
                }

                if matches!(key.as_ref(), keyboard::Key::Named(keyboard::key::Named::F5)) {
                    return Some(Action::publish(Message::BrowserReload).and_capture());
                }
                if modifiers.alt() && !modifiers.control() && !modifiers.logo() {
                    let nav_key = if matches!(modified_key, keyboard::Key::Unidentified) {
                        key
                    } else {
                        modified_key
                    };
                    match nav_key.as_ref() {
                        keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => {
                            return Some(Action::publish(Message::BrowserBack).and_capture());
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowRight) => {
                            return Some(Action::publish(Message::BrowserForward).and_capture());
                        }
                        _ => {}
                    }
                }

                let (key_str, code_str, vk, printable) = map_keyboard_to_cdp_full(
                    key,
                    modified_key,
                    *location,
                    text.as_deref(),
                    *modifiers,
                );
                if key_str.is_empty() && printable.is_none() {
                    return None;
                }
                Some(
                    Action::publish(Message::BrowserSurface(BrowserSurfaceMsg::Key {
                        key: key_str,
                        code: code_str,
                        text: printable,
                        windows_vk: vk,
                        modifiers: modifiers_to_cdp_bits(*modifiers),
                        commands: Vec::new(),
                    }))
                    .and_capture(),
                )
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        BrowserViewportPrimitive {
            tab_id: self.tab_id,
            frame: self.frame.clone(),
        }
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            browser_cursor_to_interaction(self.cursor)
        } else {
            mouse::Interaction::Idle
        }
    }
}

fn map_mouse_button(btn: mouse::Button) -> BrowserMouseButton {
    match btn {
        mouse::Button::Middle => BrowserMouseButton::Middle,
        mouse::Button::Right => BrowserMouseButton::Right,
        _ => BrowserMouseButton::Left,
    }
}

pub(crate) fn map_keyboard_to_cdp_full(
    key: &keyboard::Key,
    modified_key: &keyboard::Key,
    location: keyboard::Location,
    text: Option<&str>,
    modifiers: keyboard::Modifiers,
) -> (String, String, u32, Option<String>) {
    let suppress_text = modifiers.control() || modifiers.logo() || modifiers.alt();
    let is_numpad = location == keyboard::Location::Numpad;
    let non_control_text = text.filter(|t| !t.is_empty() && !t.chars().all(char::is_control));

    if !suppress_text {
        let char_opt = match modified_key.as_ref() {
            keyboard::Key::Character(ch) => Some(ch.to_string()),
            _ if is_numpad => non_control_text.map(ToString::to_string),
            _ => None,
        };
        if let Some(s) = char_opt {
            let printable = non_control_text
                .map(ToString::to_string)
                .or_else(|| (!s.chars().all(char::is_control)).then(|| s.clone()));
            let first = s.chars().next();
            let (code, vk) = if is_numpad {
                match first {
                    Some(c @ '0'..='9') => {
                        let digit = c as u32 - '0' as u32;
                        (format!("Numpad{c}"), 96 + digit)
                    }
                    Some('.') | Some(',') => ("NumpadDecimal".into(), 110),
                    Some('+') => ("NumpadAdd".into(), 107),
                    Some('-') => ("NumpadSubtract".into(), 109),
                    Some('*') => ("NumpadMultiply".into(), 106),
                    Some('/') => ("NumpadDivide".into(), 111),
                    Some(c) => (String::new(), c.to_ascii_uppercase() as u32),
                    None => (String::new(), 0),
                }
            } else {
                map_standard_char_code(first)
            };
            return (s, code, vk, printable);
        }
    }

    let effective_key = if matches!(modified_key, keyboard::Key::Unidentified) {
        key
    } else {
        modified_key
    };
    match effective_key.as_ref() {
        keyboard::Key::Named(named) => {
            use keyboard::key::Named;
            match named {
                Named::Enter => (
                    "Enter".into(),
                    if is_numpad {
                        "NumpadEnter".into()
                    } else {
                        "Enter".into()
                    },
                    13,
                    (!suppress_text).then(|| "\r".into()),
                ),
                Named::Backspace => ("Backspace".into(), "Backspace".into(), 8, None),
                Named::Tab => ("Tab".into(), "Tab".into(), 9, None),
                Named::Escape => ("Escape".into(), "Escape".into(), 27, None),
                Named::Delete => ("Delete".into(), "Delete".into(), 46, None),
                Named::Space => (
                    " ".into(),
                    "Space".into(),
                    32,
                    (!suppress_text).then(|| " ".into()),
                ),
                Named::ArrowLeft => ("ArrowLeft".into(), "ArrowLeft".into(), 37, None),
                Named::ArrowUp => ("ArrowUp".into(), "ArrowUp".into(), 38, None),
                Named::ArrowRight => ("ArrowRight".into(), "ArrowRight".into(), 39, None),
                Named::ArrowDown => ("ArrowDown".into(), "ArrowDown".into(), 40, None),
                Named::Home => ("Home".into(), "Home".into(), 36, None),
                Named::End => ("End".into(), "End".into(), 35, None),
                Named::PageUp => ("PageUp".into(), "PageUp".into(), 33, None),
                Named::PageDown => ("PageDown".into(), "PageDown".into(), 34, None),
                _ => (String::new(), String::new(), 0, None),
            }
        }
        keyboard::Key::Character(ch) => {
            let s = ch.to_string();
            let printable = if suppress_text {
                None
            } else {
                non_control_text
                    .map(ToString::to_string)
                    .or_else(|| (!s.chars().all(char::is_control)).then(|| s.clone()))
            };
            let (code, vk) = map_standard_char_code(s.chars().next());
            (s, code, vk, printable)
        }
        _ => (String::new(), String::new(), 0, None),
    }
}

fn map_standard_char_code(first: Option<char>) -> (String, u32) {
    match first {
        Some(c) if c.is_ascii_alphabetic() => {
            let up = c.to_ascii_uppercase();
            (format!("Key{up}"), up as u32)
        }
        Some(c) if c.is_ascii_digit() => (format!("Digit{c}"), c as u32),
        Some('-') | Some('_') => ("Minus".into(), 189),
        Some('=') | Some('+') => ("Equal".into(), 187),
        Some('[') | Some('{') => ("BracketLeft".into(), 219),
        Some(']') | Some('}') => ("BracketRight".into(), 221),
        Some('\\') | Some('|') => ("Backslash".into(), 220),
        Some(';') | Some(':') => ("Semicolon".into(), 186),
        Some('\'') | Some('"') => ("Quote".into(), 222),
        Some(',') | Some('<') => ("Comma".into(), 188),
        Some('.') | Some('>') => ("Period".into(), 190),
        Some('/') | Some('?') => ("Slash".into(), 191),
        Some('`') | Some('~') => ("Backquote".into(), 192),
        Some(c) => (String::new(), c.to_ascii_uppercase() as u32),
        None => (String::new(), 0),
    }
}

#[cfg(test)]
pub(crate) fn map_keyboard_to_cdp(
    key: &keyboard::Key,
    text: Option<&str>,
    modifiers: keyboard::Modifiers,
) -> (String, String, u32, Option<String>) {
    map_keyboard_to_cdp_full(key, key, keyboard::Location::Standard, text, modifiers)
}

/// Workspace catalog of Host-like persistent Browser Profiles (each keeping cookies/cache/logins on disk).
pub fn view_browser_profiles_screen<'a>(
    app: &'a GemaApp,
    palette: Palette,
) -> Element<'a, Message> {
    let is_list = app.settings.hosts_view == HostsViewPref::List;
    let avail_w = (app.window_width - SIDEBAR_WIDTH - 48.0).max(260.0);

    let new_profile_btn = button(
        container(
            row![
                icons::icon(icons::PLUS, 14.0, Color::WHITE),
                text("New Browser")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 13]),
    )
    .padding(0)
    .on_press(Message::OpenNewBrowserProfileDrawer)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.primary_btn_hover
            } else {
                palette.accent
            },
        )),
        border: Border {
            radius: 8.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let incognito_btn = chip_btn(
        "Quick Incognito",
        Some(icons::GLOBE),
        false,
        palette.fg,
        palette,
        Message::BrowserOpenIncognito,
    );

    let view_icon = match app.settings.hosts_view {
        HostsViewPref::Grid => icons::GRID,
        HostsViewPref::List => icons::LIST,
    };

    let toolbar = screen_toolbar(
        palette,
        row![
            new_profile_btn,
            incognito_btn,
            space::horizontal(),
            search_input_box(
                "Filter browser profiles...",
                &app.browser_profile_search,
                220.0,
                palette,
                Message::BrowserProfileSearchChanged,
            ),
            toolbar_icon_btn(view_icon, false, palette, Message::ToggleHostsView),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    );

    let q = app.browser_profile_search.trim().to_ascii_lowercase();
    let visible_profiles: Vec<&BrowserProfile> = app
        .browser_profiles
        .iter()
        .filter(|p| {
            if q.is_empty() {
                return true;
            }
            p.label.to_ascii_lowercase().contains(&q)
                || p.url.to_ascii_lowercase().contains(&q)
                || p.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q))
        })
        .collect();

    let mut content = Column::new()
        .spacing(18)
        .padding([18, 22])
        .width(Length::Fill);

    if visible_profiles.is_empty() {
        let empty_msg = if app.browser_profiles.is_empty() {
            "No saved browser profiles yet"
        } else {
            "No browser profiles match your filter"
        };
        let empty_card = container(
            column![
                icons::icon(icons::GLOBE, 28.0, palette.accent),
                text(empty_msg)
                    .size(16.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
                text("Create separate browser profiles (e.g. Facebook Account A, Facebook Account B, Coolify Prod) so each keeps its own cookies, logins, and cache across app restarts.")
                    .size(12.5)
                    .color(palette.fg_muted),
                row![
                    chip_btn(
                        "Create First Browser",
                        Some(icons::PLUS),
                        true,
                        palette.accent,
                        palette,
                        Message::OpenNewBrowserProfileDrawer,
                    ),
                    chip_btn(
                        "Open Quick Incognito",
                        Some(icons::GLOBE),
                        false,
                        palette.fg,
                        palette,
                        Message::BrowserOpenIncognito,
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12)
            .align_x(Alignment::Center),
        )
        .max_width(560)
        .padding(24)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 12.0.into(),
            },
            shadow: palette.shadow_card(),
            ..container::Style::default()
        });
        content = content.push(
            container(empty_card)
                .width(Length::Fill)
                .center_x(Length::Fill)
                .padding([24, 0]),
        );
    } else {
        content = content.push(section_heading(palette, "Saved Browsers"));
        let cards: Vec<Element<'_, Message>> = visible_profiles
            .into_iter()
            .map(|profile| view_browser_profile_card(app, profile, is_list, palette))
            .collect();
        let grid_or_list: Element<'_, Message> = if is_list {
            Column::with_children(cards)
                .spacing(8)
                .width(Length::Fill)
                .into()
        } else {
            responsive_grid(avail_w, 290.0, 12.0, cards)
        };
        content = content.push(grid_or_list);
    }

    if let Some(local_tunnels) = view_local_pf_quick_bar(app, palette) {
        content = content
            .push(section_heading(palette, "Local Tunnels"))
            .push(local_tunnels);
    }

    let body = modern_scrollable(content, palette)
        .width(Length::Fill)
        .height(Length::Fill);

    container(
        column![toolbar, body]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg)),
        ..container::Style::default()
    })
    .into()
}

fn view_browser_profile_card<'a>(
    app: &'a GemaApp,
    profile: &'a BrowserProfile,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let is_open = app.browser.tab_for_profile(&profile.id).is_some();
    let is_hovered = app.hovered_browser_profile_id.as_deref() == Some(profile.id.as_str());

    let badge_bg = if is_open {
        palette.ok
    } else {
        palette.badge_navy
    };
    let badge = container(icons::icon(icons::GLOBE, 18.0, Color::WHITE))
        .width(Length::Fixed(38.0))
        .height(Length::Fixed(38.0))
        .center_x(38.0)
        .center_y(38.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(badge_bg)),
            border: Border {
                radius: 9.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

    let subtitle = if !profile.url.trim().is_empty() {
        profile.url.clone()
    } else if !profile.tags.is_empty() {
        profile.tags.join(", ")
    } else {
        "Persistent session · Saved cookies & cache".to_string()
    };

    let mut actions = Row::new().spacing(4).align_y(Alignment::Center);
    if is_open {
        actions = actions.push(
            container(
                text("Open")
                    .size(11.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ok),
            )
            .padding([3, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.13, 0.77, 0.37, 0.14))),
                border: Border {
                    width: 1.0,
                    color: palette.ok,
                    radius: 6.0.into(),
                },
                ..container::Style::default()
            }),
        );
    }
    if is_hovered {
        actions = actions.push(toolbar_icon_btn(
            icons::PENCIL,
            false,
            palette,
            Message::OpenEditBrowserProfileDrawer(profile.id.clone()),
        ));
    }

    let menu_items = vec![
        ContextMenuItem {
            label: if is_open {
                "Focus Tab".to_string()
            } else {
                "Open Browser".to_string()
            },
            icon: Some(icons::GLOBE),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenBrowserProfile(profile.id.clone())),
        },
        ContextMenuItem {
            label: "Edit Profile".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenEditBrowserProfileDrawer(profile.id.clone())),
        },
        ContextMenuItem {
            label: "Clear Cookies & Cache".to_string(),
            icon: Some(icons::REFRESH),
            danger: true,
            divider_before: true,
            action: Box::new(Message::ClearBrowserProfileData(profile.id.clone())),
        },
        ContextMenuItem {
            label: "Delete Profile".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: false,
            action: Box::new(Message::DeleteBrowserProfile(profile.id.clone())),
        },
    ];

    let height = if is_list { 54.0 } else { 68.0 };
    let label_units = if is_list { 90 } else { 36 };
    let sub_units = if is_list { 120 } else { 42 };

    let card_btn = button(
        container(
            row![
                badge,
                clipped_col(
                    column![
                        text(truncate_visual_width(&profile.label, label_units))
                            .size(13.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                        text(truncate_visual_width(&subtitle, sub_units))
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.fg_muted)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ),
                actions,
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([0, 12])
        .align_y(Alignment::Center)
        .clip(true),
    )
    .width(Length::Fill)
    .height(Length::Fixed(height))
    .padding(0)
    .on_press(Message::OpenBrowserProfile(profile.id.clone()))
    .style(move |_, s| {
        let hovered = matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                palette.hover
            } else {
                palette.bg_elev
            })),
            border: Border {
                width: 1.0,
                color: if is_open {
                    palette.ok
                } else if hovered {
                    palette.fg_muted
                } else {
                    palette.border
                },
                radius: 10.0.into(),
            },
            shadow: palette.shadow_card(),
            ..button::Style::default()
        }
    });

    mouse_area(card_btn)
        .on_enter(Message::HoverBrowserProfile(profile.id.clone()))
        .on_exit(Message::LeaveBrowserProfile(profile.id.clone()))
        .on_right_press(Message::OpenContextMenu(menu_items))
        .into()
}

/// Top-level Browser tab view shown when `ActiveTab::Browser(tab_id)` is active.
pub fn view_browser_tab<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab_id: u64,
) -> Element<'a, Message> {
    let Some(tab) = app.browser.tab(tab_id) else {
        return container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    };

    let nav_bar = view_browser_nav_bar(app, tab, palette);
    let error_banner = tab.error.as_deref().map(|err| {
        container(
            row![
                icons::icon(icons::ALERT_TRIANGLE, 14.0, palette.danger),
                text(err)
                    .size(12.0)
                    .color(palette.danger)
                    .width(Length::Fill),
                chip_btn(
                    "Ask AI to Debug",
                    Some(icons::SPARKLES),
                    false,
                    palette.accent,
                    palette,
                    Message::BrowserDebugErrorsWithAi,
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding([8, 14])
        .style(move |_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.94, 0.27, 0.27, 0.12))),
            border: Border {
                width: 1.0,
                color: Color::from_rgba(0.94, 0.27, 0.27, 0.35),
                radius: 0.0.into(),
            },
            ..container::Style::default()
        })
    });

    let viewport: Element<'a, Message> = if let Some(frame) = &tab.latest_frame {
        let surface = Shader::new(BrowserViewportShader {
            tab_id: tab.id,
            frame_size: tab.frame_size,
            frame: Some(frame.clone()),
            cursor: tab.cursor,
            focused: tab.focused
                && !app.command_palette.open
                && app.drawer.is_none()
                && app.context_menu.is_none(),
        })
        .width(Length::Fill)
        .height(Length::Fill);
        container(surface)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_input)),
                ..container::Style::default()
            })
            .into()
    } else if let Some(page) = &tab.fallback_page {
        view_fallback_reader(page, palette)
    } else if tab.loading {
        let mode_note = if tab.is_persistent() {
            format!(
                "Loading saved session '{}' (cookies & cache preserved)",
                tab.label
            )
        } else {
            "Rendering isolated incognito session".to_string()
        };
        container(
            column![
                icons::icon(icons::GLOBE, 28.0, palette.accent),
                text(format!("Loading {}…", tab.current_url))
                    .size(14.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg),
                text(mode_note).size(12.0).color(palette.fg_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    } else {
        view_start_page(tab, palette)
    };

    let mut col = Column::new().width(Length::Fill).height(Length::Fill);
    col = col.push(nav_bar);
    if let Some(err) = error_banner {
        col = col.push(err);
    }
    col = col.push(container(viewport).width(Length::Fill).height(Length::Fill));

    if tab.inspector_open {
        col = col.push(view_browser_inspector(tab, palette));
    }

    container(col)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            ..container::Style::default()
        })
        .into()
}

fn view_browser_nav_bar<'a>(
    app: &'a GemaApp,
    tab: &'a BrowserTabState,
    palette: Palette,
) -> Element<'a, Message> {
    let back_btn = toolbar_icon_btn(icons::CHEVRON_LEFT, false, palette, Message::BrowserBack);
    let fwd_btn = toolbar_icon_btn(
        icons::CHEVRON_RIGHT,
        false,
        palette,
        Message::BrowserForward,
    );
    let reload_btn = toolbar_icon_btn(icons::REFRESH, tab.loading, palette, Message::BrowserReload);

    let url_input = text_input(
        "Enter http:// or https:// URL (e.g. facebook.com, localhost:3000)...",
        &tab.url_input,
    )
    .on_input(Message::BrowserUrlChanged)
    .on_submit(Message::BrowserNavigateSubmit)
    .size(13.0)
    .padding([7, 10])
    .width(Length::Fill)
    .style(move |_, status| {
        let focused = matches!(status, text_input::Status::Focused { .. });
        text_input::Style {
            background: Background::Color(palette.bg_input),
            border: Border {
                width: 1.0,
                color: if focused {
                    palette.accent
                } else {
                    palette.border
                },
                radius: 8.0.into(),
            },
            icon: palette.fg_muted,
            placeholder: palette.fg_muted,
            value: palette.fg,
            selection: Color::from_rgba(0.11, 0.41, 1.0, 0.3),
        }
    });

    let profile_chip: Element<'a, Message> = if let Some(pid) = &tab.profile_id {
        chip_btn(
            "Saved Session",
            Some(icons::BOOKMARK_FILLED),
            true,
            palette.ok,
            palette,
            Message::OpenEditBrowserProfileDrawer(pid.clone()),
        )
    } else {
        chip_btn(
            "Save Profile",
            Some(icons::BOOKMARK),
            false,
            palette.accent,
            palette,
            Message::OpenSaveBrowserTabAsProfileDrawer(tab.id),
        )
    };

    let tls_btn = chip_btn(
        if tab.ignore_tls_errors {
            "TLS: Self-Signed"
        } else {
            "TLS: Strict"
        },
        Some(if tab.ignore_tls_errors {
            icons::SHIELD_ALERT
        } else {
            icons::SHIELD_CHECK
        }),
        tab.ignore_tls_errors,
        if tab.ignore_tls_errors {
            palette.warn
        } else {
            palette.ok
        },
        palette,
        Message::BrowserToggleIgnoreTls,
    );

    let page_ctx_btn = chip_btn(
        "Page Ctx",
        Some(icons::SPARKLES),
        app.browser.include_in_ai,
        palette.accent,
        palette,
        Message::BrowserToggleIncludeAi,
    );

    let err_count = tab
        .console_logs
        .iter()
        .filter(|c| matches!(c.level.as_str(), "error" | "assert"))
        .count()
        + tab.network_errors.len();
    let debug_label = if err_count > 0 {
        format!("Debug Errors ({err_count})")
    } else {
        "Ask AI".to_string()
    };
    let ai_btn = chip_btn(
        &debug_label,
        Some(icons::BOT),
        err_count > 0,
        if err_count > 0 {
            palette.danger
        } else {
            palette.accent
        },
        palette,
        if err_count > 0 {
            Message::BrowserDebugErrorsWithAi
        } else {
            Message::BrowserAskAi(String::new())
        },
    );

    let inspector_btn = chip_btn(
        "Inspector",
        Some(icons::CODE),
        tab.inspector_open,
        palette.accent,
        palette,
        Message::BrowserToggleInspector,
    );

    let (engine_label, engine_color) = match &tab.engine {
        BrowserEngineMode::Idle => ("Standby", palette.fg_muted),
        BrowserEngineMode::ChromiumCdp(_) => ("Chromium CDP", palette.ok),
        BrowserEngineMode::HttpFallback => ("HTTP Reader", palette.warn),
    };
    let engine_pill = button(
        container(
            row![
                icons::icon(icons::REFRESH, 11.5, engine_color),
                text(engine_label)
                    .size(11.0)
                    .font(FONT_MEDIUM)
                    .color(engine_color)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([5, 9]),
    )
    .padding(0)
    .on_press(Message::BrowserRestartEngine)
    .style(move |_, s| button::Style {
        background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
            palette.hover
        } else {
            palette.bg_input
        })),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 7.0.into(),
        },
        ..button::Style::default()
    });

    container(
        row![
            back_btn,
            fwd_btn,
            reload_btn,
            url_input,
            profile_chip,
            tls_btn,
            page_ctx_btn,
            ai_btn,
            inspector_btn,
            engine_pill,
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([8, 12])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn view_local_pf_quick_bar<'a>(app: &'a GemaApp, palette: Palette) -> Option<Element<'a, Message>> {
    let mut active_local: Vec<_> = app
        .port_forwards
        .iter()
        .filter(|pf| pf.forward_type == PortForwardType::Local)
        .map(|pf| (pf, app.is_port_forward_active(&pf.id)))
        .collect();
    if active_local.is_empty() {
        return None;
    }
    active_local.sort_by_key(|a| std::cmp::Reverse(a.1));

    let mut chips = Row::new().spacing(6).align_y(Alignment::Center);

    for (pf, active) in active_local.into_iter().take(6) {
        let host = match pf.bind_address.trim() {
            "" | "0.0.0.0" | "::" => "127.0.0.1",
            other => other,
        };
        let url = format!("http://{host}:{}", pf.bind_port);
        let chip_color = if active { palette.ok } else { palette.fg_muted };
        let label = format!("{} (:{})", pf.label, pf.bind_port);
        chips = chips.push(chip_btn(
            &label,
            Some(icons::ARROWS_LR),
            active,
            chip_color,
            palette,
            Message::BrowserOpenUrl(url),
        ));
    }

    Some(
        container(chips)
            .width(Length::Fill)
            .padding([8, 12])
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_input)),
                border: Border {
                    width: 1.0,
                    color: palette.border,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            })
            .into(),
    )
}

fn view_start_page<'a>(tab: &'a BrowserTabState, palette: Palette) -> Element<'a, Message> {
    let quick_urls = [
        ("http://localhost:3000", "Local Dev :3000"),
        ("http://127.0.0.1:8080", "Service :8080"),
        ("http://127.0.0.1:9090", "Metrics :9090"),
    ];
    let mut quick_row = Row::new().spacing(8).align_y(Alignment::Center);
    for (url, label) in quick_urls {
        quick_row = quick_row.push(chip_btn(
            label,
            Some(icons::GLOBE),
            false,
            palette.accent,
            palette,
            Message::BrowserOpenUrl(url.to_string()),
        ));
    }

    let engine_hint = if tab.is_persistent() {
        "Persistent session: cookies, logins, and localStorage stay saved on disk across restarts."
    } else {
        "Incognito session: temporary isolated cookies and storage (cleared when tab closes)."
    };

    let card = container(
        column![
            row![
                icons::icon(icons::GLOBE, 26.0, palette.accent),
                column![
                    text(BrowserState::tab_display_title(tab))
                        .size(18.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    text(engine_hint).size(12.5).color(palette.fg_muted),
                ]
                .spacing(2),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            text("Quick Open")
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted),
            quick_row,
            row![
                icons::icon(icons::SHIELD_CHECK, 14.0, palette.ok),
                text("Policy: http:// and https:// only • Isolated 0700 Chromium profile • AI Inspector ready")
                    .size(11.5)
                    .color(palette.fg_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(16),
    )
    .max_width(640)
    .padding(24)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 12.0.into(),
        },
        shadow: palette.shadow_card(),
        ..container::Style::default()
    });

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(24)
        .into()
}

fn view_fallback_reader<'a>(
    page: &'a gema_browser::FallbackPage,
    palette: Palette,
) -> Element<'a, Message> {
    let status_color = if page.status >= 400 {
        palette.danger
    } else {
        palette.ok
    };
    let header = container(
        row![
            container(
                text(format!("HTTP {}", page.status))
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .color(status_color),
            )
            .padding([3, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    status_color.r,
                    status_color.g,
                    status_color.b,
                    0.14
                ))),
                border: Border {
                    width: 1.0,
                    color: status_color,
                    radius: 6.0.into(),
                },
                ..container::Style::default()
            }),
            text(&page.title)
                .size(14.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg)
                .width(Length::Fill),
            text(&page.content_type)
                .size(11.5)
                .font(Font::MONOSPACE)
                .color(palette.fg_muted),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([10, 16])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    });

    let mut content_col = Column::new().spacing(12).width(Length::Fill);
    if !page.body_text.trim().is_empty() {
        content_col = content_col.push(
            text(&page.body_text)
                .size(13.0)
                .font(Font::MONOSPACE)
                .color(palette.fg)
                .width(Length::Fill),
        );
    } else {
        content_col = content_col.push(
            text("(Empty response body)")
                .size(12.5)
                .color(palette.fg_muted),
        );
    }

    if !page.links.is_empty() {
        content_col = content_col.push(
            text("Discovered Links")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted),
        );
        for (href, label) in page.links.iter().take(20) {
            let display = if label.is_empty() { href } else { label };
            content_col = content_col.push(
                button(
                    row![
                        icons::icon(icons::LINK, 12.0, palette.accent),
                        text(format!("{display} — {href}"))
                            .size(12.0)
                            .color(palette.accent),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([4, 8])
                .on_press(Message::BrowserOpenUrlInNewTab(href.clone()))
                .style(move |_, s| button::Style {
                    background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
                        palette.hover
                    } else {
                        Color::TRANSPARENT
                    })),
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }),
            );
        }
    }

    let body_scroll = modern_scrollable(
        container(content_col).width(Length::Fill).padding(16),
        palette,
    )
    .width(Length::Fill)
    .height(Length::Fill);

    column![header, body_scroll]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_browser_inspector<'a>(tab: &'a BrowserTabState, palette: Palette) -> Element<'a, Message> {
    let console_count = tab.console_logs.len();
    let net_count = tab.network_errors.len();

    let console_tab = chip_btn(
        &format!("Console ({console_count})"),
        None,
        tab.inspector_tab == BrowserInspectorTab::Console,
        palette.accent,
        palette,
        Message::BrowserInspectorTabChanged(BrowserInspectorTab::Console),
    );
    let net_tab = chip_btn(
        &format!("Network ({net_count})"),
        None,
        tab.inspector_tab == BrowserInspectorTab::Network,
        palette.accent,
        palette,
        Message::BrowserInspectorTabChanged(BrowserInspectorTab::Network),
    );
    let clear_btn = chip_btn(
        "Clear",
        Some(icons::TRASH),
        false,
        palette.fg_muted,
        palette,
        Message::BrowserClearInspector,
    );
    let debug_btn = chip_btn(
        "Debug with AI",
        Some(icons::SPARKLES),
        false,
        palette.accent,
        palette,
        Message::BrowserDebugErrorsWithAi,
    );
    let close_btn = toolbar_icon_btn(
        icons::CLOSE,
        false,
        palette,
        Message::BrowserToggleInspector,
    );

    let header = container(
        row![
            console_tab,
            net_tab,
            space::horizontal(),
            debug_btn,
            clear_btn,
            close_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([6, 12])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    });

    let mut list = Column::new().spacing(4).width(Length::Fill);
    match tab.inspector_tab {
        BrowserInspectorTab::Console => {
            if tab.console_logs.is_empty() {
                list = list.push(
                    text("No console messages recorded.")
                        .size(12.0)
                        .color(palette.fg_muted),
                );
            } else {
                for entry in tab.console_logs.iter().rev() {
                    let color = match entry.level.as_str() {
                        "error" | "assert" => palette.danger,
                        "warning" | "warn" => palette.warn,
                        _ => palette.fg,
                    };
                    list = list.push(
                        text(format!("[{}] {}", entry.level, entry.text))
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(color),
                    );
                }
            }
        }
        BrowserInspectorTab::Network => {
            if tab.network_errors.is_empty() {
                list = list.push(
                    text("No HTTP >= 400 or failed network requests recorded.")
                        .size(12.0)
                        .color(palette.fg_muted),
                );
            } else {
                for err in tab.network_errors.iter().rev() {
                    let st = err
                        .status
                        .map(|s| format!("HTTP {s}"))
                        .unwrap_or_else(|| err.reason.clone());
                    list = list.push(
                        text(format!("{} {} -> {st}", err.method, err.url))
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.danger),
                    );
                }
            }
        }
    }

    let body = modern_scrollable(
        container(list).width(Length::Fill).padding([8, 12]),
        palette,
    )
    .width(Length::Fill)
    .height(Length::Fill);

    container(
        column![header, body]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(200.0))
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn chip_btn<'a>(
    label: &str,
    icon_bytes: Option<&'static [u8]>,
    active: bool,
    tint: Color,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    let fg = if active { tint } else { palette.fg };
    let mut r = Row::new().spacing(5).align_y(Alignment::Center);
    if let Some(bytes) = icon_bytes {
        r = r.push(icons::icon(bytes, 13.0, fg));
    }
    r = r.push(
        text(label.to_string())
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(fg)
            .wrapping(text::Wrapping::None),
    );
    button(container(r).padding([5, 9]))
        .padding(0)
        .on_press(on_press)
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered);
            let bg = if active {
                Color::from_rgba(tint.r, tint.g, tint.b, 0.14)
            } else if hovered {
                palette.hover
            } else {
                palette.bg_input
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: fg,
                border: Border {
                    width: 1.0,
                    color: if active { tint } else { palette.border },
                    radius: 7.0.into(),
                },
                ..button::Style::default()
            }
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_wheel_delta_for_discrete_detents_pixels_lines_and_shift() {
        assert_eq!(
            normalize_wheel_delta(mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 }, false),
            (0.0, 120.0)
        );
        assert_eq!(
            normalize_wheel_delta(mouse::ScrollDelta::Lines { x: 0.0, y: -10.0 }, false),
            (0.0, 480.0)
        );
        // Shift + vertical wheel converts to horizontal scroll
        assert_eq!(
            normalize_wheel_delta(mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 }, true),
            (120.0, 0.0)
        );

        let px_detent =
            normalize_wheel_delta(mouse::ScrollDelta::Pixels { x: 0.0, y: -15.0 }, false);
        if cfg!(target_os = "linux") {
            assert_eq!(px_detent, (0.0, 120.0));
        } else {
            assert_eq!(px_detent, (0.0, 22.5));
        }
    }

    #[test]
    fn maps_keyboard_codes_and_suppresses_printable_text_with_ctrl() {
        let (k, code, vk, txt) = map_keyboard_to_cdp(
            &keyboard::Key::Character("a".into()),
            Some("a"),
            keyboard::Modifiers::empty(),
        );
        assert_eq!(k, "a");
        assert_eq!(code, "KeyA");
        assert_eq!(vk, 'A' as u32);
        assert_eq!(txt.as_deref(), Some("a"));

        let (_, ctrl_code, ctrl_vk, ctrl_txt) = map_keyboard_to_cdp(
            &keyboard::Key::Character("a".into()),
            Some("\u{1}"),
            keyboard::Modifiers::CTRL,
        );
        assert_eq!(ctrl_code, "KeyA");
        assert_eq!(ctrl_vk, 'A' as u32);
        assert_eq!(ctrl_txt, None);

        let (_, digit_code, digit_vk, _) = map_keyboard_to_cdp(
            &keyboard::Key::Character("7".into()),
            Some("7"),
            keyboard::Modifiers::empty(),
        );
        assert_eq!(digit_code, "Digit7");
        assert_eq!(digit_vk, '7' as u32);
    }

    #[test]
    fn cdp_maps_numpad_digits_when_numlock_on_and_arrows_when_off() {
        let (k, code, vk, txt) = map_keyboard_to_cdp_full(
            &keyboard::Key::Named(keyboard::key::Named::ArrowUp),
            &keyboard::Key::Character("8".into()),
            keyboard::Location::Numpad,
            Some("8"),
            keyboard::Modifiers::empty(),
        );
        assert_eq!(k, "8");
        assert_eq!(code, "Numpad8");
        assert_eq!(vk, 104);
        assert_eq!(txt.as_deref(), Some("8"));

        let (k_off, code_off, vk_off, txt_off) = map_keyboard_to_cdp_full(
            &keyboard::Key::Named(keyboard::key::Named::ArrowUp),
            &keyboard::Key::Named(keyboard::key::Named::ArrowUp),
            keyboard::Location::Numpad,
            None,
            keyboard::Modifiers::empty(),
        );
        assert_eq!(k_off, "ArrowUp");
        assert_eq!(code_off, "ArrowUp");
        assert_eq!(vk_off, 38);
        assert_eq!(txt_off, None);
    }

    #[test]
    fn maps_browser_cursor_to_iced_mouse_interaction() {
        assert_eq!(
            browser_cursor_to_interaction(BrowserCursor::Default),
            mouse::Interaction::Idle
        );
        assert_eq!(
            browser_cursor_to_interaction(BrowserCursor::Pointer),
            mouse::Interaction::Pointer
        );
        assert_eq!(
            browser_cursor_to_interaction(BrowserCursor::Text),
            mouse::Interaction::Text
        );
        assert_eq!(
            browser_cursor_to_interaction(BrowserCursor::Grab),
            mouse::Interaction::Grab
        );
        assert_eq!(
            browser_cursor_to_interaction(BrowserCursor::NotAllowed),
            mouse::Interaction::NotAllowed
        );
        assert_eq!(
            browser_cursor_to_interaction(BrowserCursor::ResizeHorizontal),
            mouse::Interaction::ResizingHorizontally
        );
        assert_eq!(
            browser_cursor_to_interaction(BrowserCursor::ResizeVertical),
            mouse::Interaction::ResizingVertically
        );
    }

    #[test]
    fn throttles_mouse_move_within_interval_and_maps_contain_coordinates() {
        let t0 = Instant::now();
        assert!(should_emit_mouse_move(None, None, t0, (10.0, 10.0), false));
        // Too soon & small delta -> suppressed
        assert!(!should_emit_mouse_move(
            Some((10.0, 10.0)),
            Some(t0),
            t0 + Duration::from_millis(5),
            (30.0, 30.0),
            false
        ));
        // Small delta even after interval -> suppressed
        assert!(!should_emit_mouse_move(
            Some((10.0, 10.0)),
            Some(t0),
            t0 + Duration::from_millis(30),
            (11.0, 11.0),
            false
        ));
        // Past interval & significant move -> allowed
        assert!(should_emit_mouse_move(
            Some((10.0, 10.0)),
            Some(t0),
            t0 + Duration::from_millis(20),
            (30.0, 30.0),
            false
        ));
        // Drag interval is tighter (12ms)
        assert!(should_emit_mouse_move(
            Some((10.0, 10.0)),
            Some(t0),
            t0 + Duration::from_millis(13),
            (12.0, 10.0),
            true
        ));

        let (ox, oy, rw, rh) = contain_fit_rect(800.0, 600.0, 1600, 800);
        assert_eq!((ox, oy, rw, rh), (0.0, 100.0, 800.0, 400.0));
    }
}
