mod container;
mod group;
mod interaction;

pub use container::glass_container;
pub(crate) use container::{PreparedGlass, prepare_children};
pub use group::{GlassGroup, GlassInput, GlassShape, glass_group};
pub(crate) use interaction::GlassPaint;
pub use interaction::{GlassDebug, GlassInteraction};

use crate::{Hsla, Pixels, px, rgb};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

const MAX_DEPTH: u8 = 64;
const MAX_FROST: u8 = 32;
const DEFAULT_FUSION_DISTANCE: Pixels = px(20.);
pub(crate) const MAX_GLASS_MEMBERS: usize = 4;

pub(crate) const SUPPORTED: bool = cfg!(all(
    feature = "experimental-glass-renderer",
    any(target_os = "linux", target_os = "freebsd")
));

/// Creates a regular glass background for [`Styled::material`](crate::Styled::material).
/// It samples earlier paint in the same window, not the desktop behind it.
///
/// ```
/// use gpui::{Styled, div, liquid_glass, px, rgb};
///
/// let panel = div().rounded_xl().material(
///     liquid_glass().clear().depth(px(24.)).frost(px(8.))
///         .refraction(0.9).dispersion(0.15).specular(0.8).rim(0.6)
///         .tint(rgb(0x007aff)),
/// );
/// ```
pub fn liquid_glass() -> GlassMaterial {
    GlassMaterial::default()
}

/// A translucent background that refracts and blurs the window's own content.
///
/// Start with [`liquid_glass`], choose a preset, then adjust individual properties.
/// Numeric settings are clamped to the documented ranges; NaN becomes zero.
/// Optics currently require a supporting renderer on Linux or FreeBSD.
/// On other configurations, GPUI paints the fallback color instead.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
#[must_use]
pub struct GlassMaterial {
    /// Apparent lens thickness, in logical pixels (0–64).
    #[serde(deserialize_with = "deserialize_clamped::<MAX_DEPTH, _, _>")]
    pub depth: Pixels,
    /// Blur radius, in logical pixels (0–32).
    #[serde(deserialize_with = "deserialize_clamped::<MAX_FROST, _, _>")]
    pub frost: Pixels,
    /// Strength of backdrop distortion (0–1).
    #[serde(deserialize_with = "deserialize_clamped::<1, _, _>")]
    pub refraction: f32,
    /// Separation of colors in the refracted image (0–1).
    #[serde(deserialize_with = "deserialize_clamped::<1, _, _>")]
    pub dispersion: f32,
    /// Brightness of reflected highlights (0–1).
    #[serde(deserialize_with = "deserialize_clamped::<1, _, _>")]
    pub specular: f32,
    /// Strength of the edge treatment (0–1).
    #[serde(deserialize_with = "deserialize_clamped::<1, _, _>")]
    pub rim: f32,
    /// Optional tint. The renderer applies at most 35% of the color's alpha.
    pub tint: Option<Hsla>,
    /// Solid background on renderers without glass support.
    pub fallback: Hsla,
    /// Opt-in response to pointer and keyboard input on identified elements.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interaction: Option<GlassInteraction>,
}

impl Default for GlassMaterial {
    fn default() -> Self {
        Self {
            depth: px(24.),
            frost: px(8.),
            refraction: 0.9,
            dispersion: 0.15,
            specular: 0.8,
            rim: 0.6,
            tint: None,
            fallback: rgb(0x303036).into(),
            interaction: None,
        }
    }
}

impl GlassMaterial {
    /// Resets to the default frosted preset: 24 px depth, 8 px frost, 0.9
    /// refraction, 0.15 dispersion, 0.8 specular, 0.6 rim and no tint.
    pub fn regular(self) -> Self {
        Self::default()
    }

    /// Resets to a clear lens: 24 px depth, 0.7 px frost, full refraction,
    /// no dispersion, 0.7 specular and rim, and no tint.
    pub fn clear(self) -> Self {
        Self {
            frost: px(0.7),
            refraction: 1.,
            dispersion: 0.,
            specular: 0.7,
            rim: 0.7,
            ..Self::default()
        }
    }

    /// Sets the apparent lens thickness in logical pixels (0–64).
    pub fn depth(mut self, depth: Pixels) -> Self {
        self.depth = clamped(depth, MAX_DEPTH);
        self
    }

    /// Sets the blur radius in logical pixels (0–32).
    pub fn frost(mut self, frost: Pixels) -> Self {
        self.frost = clamped(frost, MAX_FROST);
        self
    }

    /// Sets the strength of backdrop distortion (0–1).
    pub fn refraction(mut self, refraction: f32) -> Self {
        self.refraction = clamped(refraction, 1);
        self
    }

    /// Sets how far refracted colors separate (0–1).
    pub fn dispersion(mut self, dispersion: f32) -> Self {
        self.dispersion = clamped(dispersion, 1);
        self
    }

    /// Sets the brightness of reflected highlights (0–1).
    pub fn specular(mut self, specular: f32) -> Self {
        self.specular = clamped(specular, 1);
        self
    }

    /// Sets the strength of the rim (0–1).
    pub fn rim(mut self, rim: f32) -> Self {
        self.rim = clamped(rim, 1);
        self
    }

    /// Tints the glass using the color's alpha as strength. Even an opaque
    /// color contributes at most 35%, leaving the backdrop visible.
    pub fn tint(mut self, color: impl Into<Hsla>) -> Self {
        self.tint = Some(clamped_color(color.into()));
        self
    }

    /// Sets the solid background used without glass support (default `#303036`).
    pub fn fallback(mut self, color: impl Into<Hsla>) -> Self {
        self.fallback = clamped_color(color.into());
        self
    }

    /// Enables pointer lighting and spring-driven hover, press and drag feedback.
    /// Give the element a stable ID, e.g. `div().id("play").material(liquid_glass().interactive())`.
    /// Without an ID the glass stays static. This does not install a click action.
    pub fn interactive(mut self) -> Self {
        self.interaction.get_or_insert_default();
        self
    }

    /// Enables interaction with custom response and lighting settings.
    pub fn with_interaction(mut self, interaction: GlassInteraction) -> Self {
        self.interaction = Some(interaction.normalized());
        self
    }

    /// Sets the amount of elastic deformation (0–1), enabling interaction.
    pub fn elasticity(mut self, amount: f32) -> Self {
        self.interaction.get_or_insert_default().elasticity = clamped(amount, 1);
        self
    }

    /// Sets the intensity of the pointer reflection (0–1), enabling interaction.
    pub fn highlight(mut self, amount: f32) -> Self {
        self.interaction.get_or_insert_default().highlight = clamped(amount, 1);
        self
    }

    /// Sets the reduction in optical thickness on press (0–64 px), enabling interaction.
    pub fn press_depth(mut self, depth: Pixels) -> Self {
        self.interaction.get_or_insert_default().press_depth = clamped(depth, MAX_DEPTH);
        self
    }

    // Public fields can also be set directly. Check them before recording paint.
    pub(crate) fn normalized(self) -> Self {
        Self {
            depth: clamped(self.depth, MAX_DEPTH),
            frost: clamped(self.frost, MAX_FROST),
            refraction: clamped(self.refraction, 1),
            dispersion: clamped(self.dispersion, 1),
            specular: clamped(self.specular, 1),
            rim: clamped(self.rim, 1),
            tint: self.tint.map(clamped_color),
            fallback: clamped_color(self.fallback),
            interaction: self.interaction.map(GlassInteraction::normalized),
        }
    }
}

fn clamped<T: Into<f32> + From<f32>>(value: T, max: u8) -> T {
    let value = value.into();
    T::from(if value.is_nan() {
        0.
    } else {
        value.clamp(0., f32::from(max))
    })
}

fn clamped_color(color: Hsla) -> Hsla {
    Hsla {
        h: clamped(color.h, 1),
        s: clamped(color.s, 1),
        l: clamped(color.l, 1),
        a: clamped(color.a, 1),
    }
}

fn deserialize_clamped<'de, const MAX: u8, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Into<f32> + From<f32>,
{
    T::deserialize(deserializer).map(|value| clamped(value, MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fill, Refineable as _, Style, StyleRefinement, Styled, div, red, rgba};

    #[test]
    fn glass_presets_and_parameter_limits() {
        let clear = liquid_glass().tint(red()).clear();
        assert_eq!(
            clear,
            GlassMaterial {
                depth: px(24.),
                frost: px(0.7),
                refraction: 1.,
                dispersion: 0.,
                specular: 0.7,
                rim: 0.7,
                tint: None,
                fallback: liquid_glass().fallback,
                interaction: None,
            }
        );
        assert_eq!(clear.regular(), liquid_glass());
        assert!(liquid_glass().frost > clear.frost);

        let material = clear
            .depth(px(f32::INFINITY))
            .frost(px(90.))
            .refraction(f32::NAN)
            .dispersion(-1.)
            .specular(2.)
            .rim(f32::NEG_INFINITY)
            .tint(rgb(0x007aff))
            .fallback(red());
        assert_eq!(
            material,
            GlassMaterial {
                depth: px(64.),
                frost: px(32.),
                refraction: 0.,
                dispersion: 0.,
                specular: 1.,
                rim: 0.,
                tint: Some(rgb(0x007aff).into()),
                fallback: red(),
                interaction: None,
            }
        );
    }

    #[test]
    fn glass_and_color_replace_each_other_in_style_refinements() {
        let material = liquid_glass().tint(rgba(0x007aff80));
        let mut panel = div().rounded_xl().bg(red()).material(material);
        let mut style = Style::default().refined(panel.style().clone());
        assert_eq!(style.background, Some(Fill::Glass(material)));
        assert!(!style.has_opaque_background());
        assert_eq!(material.tint.unwrap().a, 128. / 255.);
        style.refine(&StyleRefinement::default().bg(red()));
        assert_eq!(style.background, Some(Fill::from(red())));
        let refinement = StyleRefinement::default().material(material);
        assert!(refinement.only_affects_paint());
        style.refine(&refinement);
        assert_eq!(style.background, Some(Fill::Glass(material)));
        assert_eq!(panel.bg(red()).style().background, Some(Fill::from(red())));
    }

    #[test]
    fn glass_fill_round_trips_and_clamps_deserialized_settings() {
        let glass = liquid_glass()
            .clear()
            .tint(rgba(0x007aff80))
            .interactive()
            .elasticity(8.)
            .press_depth(px(-4.))
            .highlight(f32::NAN);
        assert_eq!(
            glass.interaction,
            Some(GlassInteraction {
                elasticity: 1.,
                press_depth: px(0.),
                highlight: 0.,
                ..Default::default()
            })
        );
        let fill = Fill::Glass(glass);
        let json = serde_json::to_value(&fill).unwrap();
        assert_eq!(serde_json::from_value::<Fill>(json).unwrap(), fill);
        let fill: Fill =
            serde_json::from_str(r#"{"Glass":{"depth":80,"frost":-2,"rim":1.5}}"#).unwrap();
        assert_eq!(
            fill,
            Fill::Glass(liquid_glass().depth(px(64.)).frost(px(0.)).rim(1.))
        );
    }
}
