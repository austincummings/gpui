#[cfg(debug_assertions)]
use crate::BorderStyle;
use crate::{App, Bounds, Edges, Fill, Pixels, Style, Window, color::BackgroundTag, quad};

/// Use this struct for interfacing with the 'debug_below' styling from your own elements.
/// If a parent element has this style set on it, then this struct will be set as a global in
/// GPUI.
#[cfg(debug_assertions)]
pub struct DebugBelow;

#[cfg(debug_assertions)]
impl crate::Global for DebugBelow {}

impl Style {
    /// Paints the background of an element styled with this style.
    pub fn paint(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        self.paint_with_state(
            bounds,
            window,
            cx,
            #[cfg(feature = "experimental-glass")]
            None,
            continuation,
        );
    }

    pub(crate) fn paint_with_state(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        #[cfg(feature = "experimental-glass")] glass: Option<crate::glass::GlassPaint>,
        continuation: impl FnOnce(&mut Window, &mut App),
    ) {
        #[cfg(debug_assertions)]
        if self.debug_below {
            cx.set_global(DebugBelow)
        }

        #[cfg(debug_assertions)]
        if self.debug || cx.has_global::<DebugBelow>() {
            window.paint_quad(crate::outline(bounds, crate::red(), BorderStyle::default()));
        }

        let rem_size = window.rem_size();
        let corner_radii = self
            .corner_radii
            .to_pixels(rem_size)
            .clamp_radii_for_quad_size(bounds.size);

        window.paint_drop_shadows(bounds, corner_radii, &self.box_shadow);

        let background = match self.background {
            Some(Fill::Color(color)) => Some(color),
            #[cfg(feature = "experimental-glass")]
            Some(Fill::Glass(material)) => {
                if crate::glass::SUPPORTED {
                    let paint = glass.unwrap_or_else(|| {
                        crate::glass::GlassPaint::resting(bounds, material.normalized())
                    });
                    let radii = self
                        .corner_radii
                        .to_pixels(rem_size)
                        .clamp_radii_for_quad_size(paint.bounds.size);
                    window.paint_glass(paint, radii);
                    None
                } else {
                    Some(material.normalized().fallback.into())
                }
            }
            None => None,
        };
        if let Some(color) = background
            && !color.is_transparent()
        {
            let mut border_color = match color.tag {
                BackgroundTag::Solid
                | BackgroundTag::PatternSlash
                | BackgroundTag::Checkerboard => color.solid,
                BackgroundTag::LinearGradient => color.colors[0].color,
            };
            border_color.a = 0.;
            window.paint_quad(quad(
                bounds,
                corner_radii,
                color,
                Edges::default(),
                border_color,
                self.border_style,
            ));
        }

        window.paint_inset_shadows(bounds, corner_radii, &self.box_shadow);

        continuation(window, cx);

        if self.is_border_visible() {
            let border_widths = self.border_widths.to_pixels(rem_size);
            let mut background = self.border_color.unwrap_or_default();
            background.a = 0.;
            window.paint_quad(quad(
                bounds,
                corner_radii,
                background,
                border_widths,
                self.border_color.unwrap_or_default(),
                self.border_style,
            ));
        }

        #[cfg(debug_assertions)]
        if self.debug_below {
            cx.remove_global::<DebugBelow>();
        }
    }

    fn is_border_visible(&self) -> bool {
        self.border_color
            .is_some_and(|color| !color.is_transparent())
            && self.border_widths.any(|length| !length.is_zero())
    }
}
