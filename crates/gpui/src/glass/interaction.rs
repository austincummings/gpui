use super::{GlassInput, GlassMaterial, MAX_DEPTH, clamped};
use crate::elements::GroupHitbox;
use crate::{
    App, Bounds, Fill, GlobalElementId, Hitbox, Instant, InteractiveElementState, MouseButton,
    MouseMoveEvent, Pixels, Point, Rgba, SpringConfig, SpringState, Style, Window, point, px, size,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Visualize the lens geometry instead of the transmitted color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum GlassDebug {
    /// Render the material normally.
    #[default]
    Off,
    /// Show surface normals in RGB.
    Normals,
    /// Show the refraction vector in red and green.
    Displacement,
}

/// Settings for [`GlassMaterial::with_interaction`]. The spring drives both
/// interaction and changes to the underlying material, including its tint.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct GlassInteraction {
    /// Strength of the silhouette deformation (0–1).
    pub elasticity: f32,
    /// Amount of optical depth lost on press (0–64 logical pixels).
    pub press_depth: Pixels,
    /// Intensity of the local pointer highlight (0–1).
    pub highlight: f32,
    /// Clockwise rotation of the upper-left light in degrees (0–360).
    pub light_rotation: f32,
    /// Spring stiffness (10–2000).
    pub stiffness: f32,
    /// Spring damping (1–100).
    pub damping: f32,
    /// Spring mass (0.1–5).
    pub mass: f32,
    /// Playback rate (0.1–2).
    pub speed: f32,
    /// Optional shader diagnostic.
    pub debug: GlassDebug,
}

impl Default for GlassInteraction {
    fn default() -> Self {
        Self {
            elasticity: 0.75,
            press_depth: px(6.),
            highlight: 0.8,
            light_rotation: 0.,
            stiffness: 520.,
            damping: 30.,
            mass: 1.,
            speed: 1.,
            debug: GlassDebug::Off,
        }
    }
}

impl GlassInteraction {
    pub(super) fn normalized(self) -> Self {
        let range = |value: f32, min, max| {
            if value.is_nan() {
                min
            } else {
                value.clamp(min, max)
            }
        };
        Self {
            elasticity: clamped(self.elasticity, 1),
            press_depth: clamped(self.press_depth, MAX_DEPTH),
            highlight: clamped(self.highlight, 1),
            light_rotation: range(self.light_rotation, 0., 360.),
            stiffness: range(self.stiffness, 10., 2000.),
            damping: range(self.damping, 1., 100.),
            mass: range(self.mass, 0.1, 5.),
            speed: range(self.speed, 0.1, 2.),
            debug: self.debug,
        }
    }
}

impl Style {
    pub(crate) fn interactive_glass(&self) -> Option<GlassMaterial> {
        if super::SUPPORTED
            && let Some(Fill::Glass(material)) = self.background
            && material.interaction.is_some()
        {
            return Some(material);
        }
        None
    }
}

/// Only the lens changes geometry. Layout, hitboxes, focus rings and child
/// paint all use the original bounds.
pub(crate) struct GlassPaint {
    pub bounds: Bounds<Pixels>,
    pub material: GlassMaterial,
    pub contact: Point<Pixels>,
    pub highlight: f32,
    pub pressure: f32,
    pub fusion: Option<std::rc::Rc<crate::GlassFusion>>,
}

impl GlassPaint {
    pub(crate) fn resting(bounds: Bounds<Pixels>, material: GlassMaterial) -> Self {
        Self {
            bounds,
            material,
            contact: bounds.center(),
            highlight: 0.,
            pressure: 0.,
            fusion: None,
        }
    }

    pub(crate) fn from_style(
        style: &Style,
        id: Option<&GlobalElementId>,
        hitbox: Option<&Hitbox>,
        element: Option<&InteractiveElementState>,
        now: Option<Instant>,
        window: &mut Window,
        cx: &App,
    ) -> Option<Self> {
        Some(Self::interactive(
            style.interactive_glass()?,
            id?,
            hitbox?,
            element?,
            now.unwrap_or_else(|| cx.background_executor().now()),
            window,
            cx,
        ))
    }

    fn interactive(
        material: GlassMaterial,
        id: &GlobalElementId,
        hitbox: &Hitbox,
        element: &InteractiveElementState,
        now: Instant,
        window: &mut Window,
        cx: &App,
    ) -> Self {
        let material = material.normalized();
        let settings = material.interaction.expect("interactive glass");
        let bounds = hitbox.bounds;
        let mouse = window.mouse_position();
        let keyboard = element
            .pending_keyboard_down
            .as_ref()
            .is_some_and(|key| *key.borrow() == Some(window.focus_generation()));
        let pressed = element.pending_mouse_down.as_ref().is_some_and(|down| {
            down.borrow()
                .as_ref()
                .is_some_and(|event| event.button == MouseButton::Left)
        });
        let hovered = window.track_hover(GroupHitbox::Static(hitbox.id), None, cx);
        let proximity = bounds
            .dilate(px(24.))
            .intersect(&hitbox.content_mask.bounds);
        let nearby = window.is_window_hovered()
            && !window.last_input_was_keyboard()
            && !window.last_input_was_touch()
            && !cx.has_active_drag()
            && !bounds.contains(&mouse)
            && proximity.contains(&mouse);

        // Hover transitions alone don't invalidate a stationary or cached
        // view when the pointer travels *within* the lens. Notify only its
        // owner, and include the first move out so the reflection fades.
        if settings.highlight > 0. {
            let view = window.current_view();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture()
                    && (hovered || nearby || pressed || proximity.contains(&event.position))
                {
                    cx.notify(view);
                }
            });
        }

        let strength = if hovered || pressed || keyboard {
            1.
        } else if nearby {
            let nearest = mouse.clamp(&bounds.origin, &bounds.bottom_right());
            0.45 * (1. - (mouse - nearest).magnitude() as f32 / 24.).max(0.)
        } else {
            0.
        };
        Self::animate(
            material,
            id,
            Response {
                bounds,
                hovered,
                pressed,
                keyboard,
                strength,
            },
            now,
            window,
            cx,
        )
    }

    pub(super) fn for_control(
        material: GlassMaterial,
        id: &GlobalElementId,
        bounds: Bounds<Pixels>,
        input: GlassInput,
        window: &mut Window,
        cx: &App,
    ) -> Self {
        let (hovered, pressed, keyboard) = match input {
            GlassInput::Idle => (false, false, false),
            GlassInput::Hovered => (true, false, false),
            GlassInput::Pressed => (true, true, false),
            GlassInput::Keyboard => (false, false, true),
        };
        if hovered && material.interaction.is_some_and(|s| s.highlight > 0.) {
            let view = window.current_view();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() {
                    cx.notify(view);
                }
            });
        }
        Self::animate(
            material,
            id,
            Response {
                bounds,
                hovered,
                pressed,
                keyboard,
                strength: f32::from(hovered || keyboard),
            },
            cx.background_executor().now(),
            window,
            cx,
        )
    }

    fn animate(
        material: GlassMaterial,
        id: &GlobalElementId,
        response: Response,
        now: Instant,
        window: &mut Window,
        cx: &App,
    ) -> Self {
        let Response {
            bounds,
            hovered,
            pressed,
            keyboard,
            strength,
        } = response;
        let settings = material.interaction.expect("interactive glass");
        let mouse = window.mouse_position();
        let center = bounds.center();
        window.with_element_state_mut(id, |state: &mut Option<Motion>, window| {
            let motion = state.get_or_insert_with(|| Motion::new(now, center, material));
            let reduce = cx.reduce_motion();
            let config = SpringConfig::new(settings.stiffness, settings.damping, settings.mass);
            let elapsed = (now - motion.updated).as_secs_f32() * settings.speed;
            motion.updated = now;
            let mut moving = false;
            let mut drive = |channel: &mut Channel, target: f32| {
                if !reduce && channel.advance(config, elapsed, target) {
                    moving = true;
                } else {
                    *channel = Channel::at(target);
                }
                channel.state.position
            };

            let hover = drive(&mut motion.hover, f32::from(hovered)).clamp(-0.2, 1.2);
            let pressure =
                drive(&mut motion.press, f32::from(pressed || keyboard)).clamp(-0.3, 1.2);
            if strength > 0. {
                motion.contact = if keyboard { center } else { mouse };
            }
            let highlight = drive(&mut motion.light, strength).clamp(0., 1.) * settings.highlight;

            // Lag the trailing edge only while dragging. Layout changes,
            // including re-centering the panel on resize, must not stretch it.
            let mut trail = |channel: &mut Channel, coordinate: Pixels| {
                if !pressed && !motion.dragging {
                    *channel = Channel::at(coordinate.into());
                }
                let lag = px(drive(channel, coordinate.into())) - coordinate;
                lag.clamp(px(-48.), px(48.)) * (0.25 * settings.elasticity)
            };
            let offset = point(
                trail(&mut motion.x, center.x),
                trail(&mut motion.y, center.y),
            );
            motion.dragging = pressed || offset.x.abs() > px(0.01) || offset.y.abs() > px(0.01);
            let targets = optics(material);
            let values = std::array::from_fn(|i| drive(&mut motion.optics[i], targets[i]));
            if moving {
                window.request_animation_frame();
            }
            Self {
                bounds: if reduce {
                    bounds
                } else {
                    deform(bounds, offset, settings.elasticity, hover, pressure)
                },
                material: shade(material, values, hover, pressure),
                contact: motion.contact,
                highlight,
                pressure,
                fusion: None,
            }
        })
    }
}

struct Response {
    bounds: Bounds<Pixels>,
    hovered: bool,
    pressed: bool,
    keyboard: bool,
    strength: f32,
}

fn deform(
    bounds: Bounds<Pixels>,
    offset: Point<Pixels>,
    elasticity: f32,
    hover: f32,
    pressure: f32,
) -> Bounds<Pixels> {
    let amount = bounds.size.width.min(bounds.size.height).min(px(100.)) * elasticity;
    let width = bounds.size.width + amount * (hover * 0.04 + pressure * 0.045) + offset.x.abs();
    let height = bounds.size.height + amount * (hover * 0.04 - pressure * 0.105) + offset.y.abs();
    Bounds::centered_at(bounds.center() + offset * 0.5, size(width, height))
}

// Animate associated RGB so a fading tint doesn't darken on its way to clear.
fn optics(glass: GlassMaterial) -> [f32; 10] {
    let tint = glass.tint.map(|color| color.to_rgb()).unwrap_or_default();
    [
        glass.depth.into(),
        glass.frost.into(),
        glass.refraction,
        glass.dispersion,
        glass.specular,
        glass.rim,
        tint.r * tint.a,
        tint.g * tint.a,
        tint.b * tint.a,
        tint.a,
    ]
}

fn shade(material: GlassMaterial, values: [f32; 10], hover: f32, pressure: f32) -> GlassMaterial {
    let [
        depth,
        frost,
        refraction,
        dispersion,
        specular,
        rim,
        r,
        g,
        b,
        a,
    ] = values;
    let tint = (a > 0.).then(|| {
        Rgba {
            r: (r / a).clamp(0., 1.),
            g: (g / a).clamp(0., 1.),
            b: (b / a).clamp(0., 1.),
            a: a.min(1.),
        }
        .into()
    });
    GlassMaterial {
        depth: px(depth + 3. * hover * (1. - pressure)),
        frost: px(frost * (1. - 0.28 * hover - 0.32 * pressure)),
        refraction: refraction + 0.05 * (hover + pressure),
        dispersion,
        specular: specular + 0.16 * hover + 0.12 * pressure,
        rim,
        tint,
        fallback: material.fallback,
        interaction: material.interaction,
    }
    .normalized()
}

struct Motion {
    updated: Instant,
    contact: Point<Pixels>,
    hover: Channel,
    press: Channel,
    light: Channel,
    dragging: bool,
    x: Channel,
    y: Channel,
    optics: [Channel; 10],
}

impl Motion {
    fn new(updated: Instant, contact: Point<Pixels>, material: GlassMaterial) -> Self {
        Self {
            updated,
            contact,
            hover: Channel::at(0.),
            press: Channel::at(0.),
            light: Channel::at(0.),
            dragging: false,
            x: Channel::at(contact.x.into()),
            y: Channel::at(contact.y.into()),
            optics: optics(material).map(Channel::at),
        }
    }
}

struct Channel {
    state: SpringState,
    target: f32,
}

impl Channel {
    fn at(position: f32) -> Self {
        Self {
            state: SpringState {
                position,
                velocity: 0.,
            },
            target: position,
        }
    }

    fn advance(&mut self, config: SpringConfig, elapsed: f32, target: f32) -> bool {
        // Integrate the *previous* destination before retargeting, so input
        // after a long idle doesn't teleport and interruptions keep velocity.
        if self.state.position != self.target || self.state.velocity != 0. {
            self.state = config.step(self.state, self.target, elapsed);
        }
        self.target = target;
        !config.is_settled(self.state, target, 0.001)
    }
}
