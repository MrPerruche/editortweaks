//! Dragging sliders further.
//!
//! - Alt-drag ([`alt`]): while Alt ([`keybinds::KEEP_DRAGGING_SLIDERS`], rebindable) is held during
//!   a drag, the value keeps changing as long as the mouse is away from where Alt was pressed:
//!   faster the farther it is and the larger the value is. Shift and Control slow it down, as they
//!   do normal drags. Releasing Alt carries on as a normal drag from there.
//! - With [`LIFT_SLIDER_LIMITS`] (a setting), no drag of a slider of the vehicle editor's values
//!   stops at the slider's ends (plain, Shift, Ctrl or Alt): values only stop at the property's own
//!   limits (`property_limits` and its rules, some of which stop drags before typed values:
//!   `drag_min`). Arrow keys still stop at the ends, and so do all other sliders
//!   (`property_limits::slider_limit`). An absolute drag (the value under the cursor) past an end
//!   carries on by the mouse's movement, as far as it would move the cursor over the slider
//!   (`slider_math::Absolute`): the game keeps the hidden cursor over the slider meanwhile, so it
//!   never meets the screen's edges.
//! - A slider whose ends are the same value (`MinValue == MaxValue`) drags relatively, as Shift or
//!   Ctrl make other drags, when its limits are lifted: an absolute drag would never leave that
//!   value.
//! - The cursor of an absolute drag stays in the game's window, as a single monitor's edges would
//!   keep it: with more monitors it would wander off to them, and show there when the drag ends.
//! - A drag ends once the mouse button has been up for a moment (`slider_math::ButtonWatch`), even
//!   if the game never got its release: the game only ends a drag in `OnReleased`, and keeps
//!   dragging on every mouse move until then (a vanilla hole: the release can be lost to the window
//!   losing focus mid-drag). It then commits the value, as that release would have.
//! - When a property stops a dragged value at its limit, the drag carries on from there
//!   ([`limit`]): moving back takes effect right away. The row's other sliders show the values kept
//!   too (with the axes locked, the game gave them the dragged value).
//!
//! How: the slider's mouse move handler (`game::slider_drag`) is hooked ([`on_mouse_move`]). Its
//! clamp to the slider's range is removed from its code or put back, as the setting and the dragged
//! slider say when a drag moves; `property_limits` then keeps the out-of-range value when it's set.
//! Where the mod moves the value itself (Alt-drags, absolute drags past an end), the game sees a
//! Shift-drag that didn't move: it keeps the value (set as the drag's value beforehand), sends it
//! on once per frame, and keeps the cursor over the slider. All the mod knows about the drag going
//! on is one [`drag::Drag`], dropped when it ends; the maths is in the `slider_math` crate, tested.

mod alt;
mod drag;
mod event;
mod limit;

use core::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use slider_math::{Button, Move, Step};

use super::keybinds;
use super::property_limits;
use crate::framework::hook;
use crate::framework::settings::Toggle;
use crate::framework::timings;
use crate::game::property_widget::{self, PropertyWidgets};
use crate::game::reflection::{self, Function};
use crate::game::slate::{Geometry, PointerEvent};
use crate::game::slider::{self, RangeFields, SetValueInternalFn, ValueFields};
use crate::game::slider_drag::{self, DragModes, MouseDrag, MouseMoveFn};
use crate::platform::cursor;
use crate::platform::keyboard;
use crate::prelude::*;

pub(crate) use limit::stored;

/// Lift the slider's own limits from every kind of drag in the vehicle editor, so only the
/// property's limits apply.
pub static LIFT_SLIDER_LIMITS: Toggle = Toggle::new(
    "LiftSliderLimits",
    "Drag past slider ends",
    "In the vehicle editor, dragging a brick's slider carries on past its ends, up to the \
     property's own limits. Arrow keys still stop at the ends.",
    true,
);

pub struct SliderDrag;

static MOUSE_DRAG: OnceLock<MouseDrag> = OnceLock::new();
static MOUSE_MOVE: OnceLock<MouseMoveFn> = OnceLock::new();
/// Which drags are absolute; unknown, absolute drags are left to the game (past the ends, they stop
/// where the hidden cursor meets the window's edge).
static DRAG_MODES: OnceLock<DragModes> = OnceLock::new();
/// `SetValueInternal` as the game calls it, i.e. through `property_limits`' hook.
static SET_VALUE_INTERNAL: OnceLock<SetValueInternalFn> = OnceLock::new();
/// Set once reflection is available; until then (or if it fails) drags stay as they are.
static SLIDERS: OnceLock<Sliders> = OnceLock::new();

/// The game's slider code and fields this feature uses.
struct Sliders {
    drag: &'static MouseDrag,
    set_value_internal: SetValueInternalFn,
    fields: ValueFields,
    range: RangeFields,
    /// Finds the property row of a dragged slider, whose other sliders may need updating.
    rows: Option<PropertyWidgets>,
    /// Whether drags may carry on past the slider's ends: sliders keep values outside of their
    /// range (`property_limits`). Otherwise `SetValueInternal` would clamp them anyway, and drags
    /// would carry on past the end unseen.
    can_lift: bool,
    /// Whether they do now: the clamp is lifted from the game's code (see [`sync_limits`]).
    lifted: AtomicBool,
    /// Whether lifting or restoring the clamp failed: it's left as it is.
    stuck: AtomicBool,
    /// The slider's reflected Blueprint event `UpdateIsDragging(bool)`, which `OnReleased` calls
    /// once a drag ends ([`event::end_drag`]), and the offset of its parameter.
    update_is_dragging: Option<(Function, usize)>,
}

/// Whether a slider is being dragged. Game thread only.
pub fn is_dragging() -> bool {
    drag::with_current(|_| ()).is_some()
}

impl Feature for SliderDrag {
    fn id(&self) -> &'static str {
        "slider_drag"
    }

    fn on_load(&self) -> LoadResult {
        let drag = slider_drag::mouse_drag()?;
        let set_value_internal = slider::SET_VALUE_INTERNAL.resolve()?;
        let target = drag.mouse_move;
        let _ = MOUSE_DRAG.set(drag);
        // SAFETY: the start of SetValueInternal, whose signature `SetValueInternalFn` is.
        let set_value_internal =
            unsafe { core::mem::transmute::<*const u8, SetValueInternalFn>(set_value_internal) };
        let _ = SET_VALUE_INTERNAL.set(set_value_internal);
        match slider_drag::drag_modes() {
            Ok(modes) => {
                let _ = DRAG_MODES.set(modes);
            }
            Err(reason) => log!("absolute drags stop at the window's edges: {reason}"),
        }
        // SAFETY: `target` is the start of NativeOnMouseMove, and `on_mouse_move` has its
        // signature.
        unsafe {
            hook::install_typed(
                slider_drag::DRAGGING_CHECK.name,
                target,
                on_mouse_move as MouseMoveFn,
                &MOUSE_MOVE,
            )
        }
    }

    fn on_engine_init(&self) {
        match engine_init() {
            Ok(true) => log!("active (drags may go past the slider's ends: a setting)"),
            Ok(false) => log!("active (drags stop at the slider's ends)"),
            Err(reason) => log!("inactive: {reason}"),
        }
    }
}

fn engine_init() -> Result<bool, String> {
    let (Some(drag), Some(&set_value_internal)) = (MOUSE_DRAG.get(), SET_VALUE_INTERNAL.get())
    else {
        return Err("not loaded".into());
    };
    let sliders = Sliders {
        drag,
        set_value_internal,
        fields: slider::value_fields()?,
        range: slider::range_fields()?,
        rows: property_widget::property_widgets()
            .inspect_err(|reason| {
                log!("locked axes show values past a limit until released: {reason}")
            })
            .ok(),
        can_lift: can_lift(),
        lifted: AtomicBool::new(false),
        stuck: AtomicBool::new(false),
        update_is_dragging: update_is_dragging()
            .inspect_err(|reason| log!("a stuck drag ends without its Blueprint event: {reason}"))
            .ok(),
    };
    let can_lift = sliders.can_lift;
    let _ = SLIDERS.set(sliders);
    Ok(can_lift)
}

/// The slider's `UpdateIsDragging(bool)` event and the offset of its parameter.
fn update_is_dragging() -> Result<(Function, usize), String> {
    let class =
        reflection::find_class("BrickSliderWidget").ok_or("class BrickSliderWidget not found")?;
    let function = Function::find(class, "UpdateIsDragging")?;
    let parameter = function.only_parameter(&["BoolProperty"], 1)?;
    Ok((function, parameter))
}

/// Whether the drag's clamp to the slider's range may be lifted: sliders keep values outside of
/// their range (`property_limits`).
fn can_lift() -> bool {
    let keeps = property_limits::keeps_slider_values();
    if !keeps {
        log!("drags stop at the slider's ends: sliders clamp their values");
    }
    keeps
}

/// Lifts the drag's clamp to the slider's range, or puts it back, as [`LIFT_SLIDER_LIMITS`] and
/// the dragged `slider` say now. Whether drags carry on past the slider's ends.
///
/// # Safety
/// Game thread only, outside of `NativeOnMouseMove` (whose code holds the clamp).
unsafe fn sync_limits(sliders: &Sliders, slider: *const c_void) -> bool {
    let lifted = sliders.lifted.load(Ordering::Relaxed);
    let wanted = sliders.can_lift
        && LIFT_SLIDER_LIMITS.get()
        && property_limits::slider_limit(slider).is_some();
    if wanted == lifted || sliders.stuck.load(Ordering::Relaxed) {
        return lifted;
    }
    // SAFETY: per the contract, nothing runs the clamp meanwhile.
    let done = unsafe {
        if wanted {
            sliders.drag.lift_clamp()
        } else {
            sliders.drag.restore_clamp()
        }
    };
    match done {
        Ok(()) => {
            sliders.lifted.store(wanted, Ordering::Relaxed);
            wanted
        }
        Err(reason) => {
            log!("drag limits left as they are: {reason}");
            sliders.stuck.store(true, Ordering::Relaxed);
            lifted
        }
    }
}

/// How a mouse move of a drag goes on, once the drag is known to go on.
enum Kind {
    /// Alt held: [`alt`] moves the value.
    Alt,
    /// The game's relative drag (Shift, Control, or a distance type).
    Relative,
    /// An absolute drag left to the game: not lifted, or the drag modes are unknown.
    GameAbsolute,
    /// An absolute drag of a slider whose ends are the same value, with lifted limits: dragged
    /// relatively instead.
    Degenerate,
    /// An absolute drag with lifted limits: maybe past an end.
    Absolute,
}

unsafe extern "C" fn on_mouse_move(
    slider: *mut c_void,
    reply: *mut c_void,
    geometry: *const Geometry,
    event: *const PointerEvent,
) -> *mut c_void {
    let _span = timings::span("slider_drag::on_mouse_move");
    let original = *MOUSE_MOVE.get().expect("hook recorded before use");
    // SAFETY: forwards the caller's arguments (the event possibly changed meanwhile, see `event`).
    let call = || unsafe {
        timings::game(slider_drag::DRAGGING_CHECK.name, || {
            original(slider, reply, geometry, event)
        })
    };

    let Some(sliders) = SLIDERS.get() else {
        return call();
    };
    // SAFETY: NativeOnMouseMove is a UBrickSliderWidget member, so `slider` is one.
    if !unsafe { sliders.drag.is_dragging(slider) } {
        // Moves come before a drag starts: whatever was known about a drag of it is over.
        drag::forget(slider);
        return call();
    }
    let button_up = !cursor::primary_button_down() && keyboard::is_game_focused();
    match drag::button(slider, button_up, Instant::now()) {
        Button::Down => {}
        Button::Released => {
            drag::stop_alt();
            // SAFETY: a live slider being dragged, on the game thread.
            return unsafe { event::as_not_dragging(sliders, slider, call) };
        }
        Button::Lost => {
            // SAFETY: as above.
            unsafe { event::end_drag(sliders, slider) };
            return call();
        }
    }

    // SAFETY: on the game thread, before NativeOnMouseMove runs.
    let lifted = unsafe { sync_limits(sliders, slider) };
    // SAFETY: the caller's event and geometry, valid during the call.
    let (x, moved, left, width, modifier_keys) = unsafe {
        (
            (*event).screen_space_position[0],
            (*event).cursor_delta[0],
            (*geometry).absolute_left(),
            (*geometry).absolute_width(),
            (*event).modifier_keys,
        )
    };
    // SAFETY: a live slider being dragged.
    let kind = unsafe { kind_of(sliders, slider, lifted, modifier_keys) };
    if !matches!(kind, Kind::Alt) {
        drag::stop_alt();
    }
    // SAFETY (all arms): a live slider being dragged, on the game thread; the caller's event, which
    // only this thread uses during the call, restored before returning.
    let reply = match kind {
        Kind::Alt => {
            alt::moved(slider, moved, width);
            return unsafe { event::as_still_shift_drag(event.cast_mut(), call) };
        }
        Kind::Relative => limit::drag_step(sliders, slider, call),
        Kind::GameAbsolute => {
            let reply = limit::drag_step(sliders, slider, call);
            keep_cursor_in_window();
            reply
        }
        Kind::Degenerate => unsafe {
            event::with_modifier_keys(
                event.cast_mut(),
                slider_math::toggle_control(modifier_keys),
                || limit::drag_step(sliders, slider, call),
            )
        },
        Kind::Absolute => {
            let (min, max) = unsafe { sliders.range.get(slider) };
            let current = unsafe { sliders.drag.drag_value(slider) };
            let step = drag::absolute(
                slider,
                &Move {
                    x,
                    moved,
                    left,
                    width,
                    min,
                    max,
                    current,
                },
            );
            match step {
                Step::Game => {
                    let reply = limit::drag_step(sliders, slider, call);
                    keep_cursor_in_window();
                    reply
                }
                Step::Set(value) => unsafe {
                    let (low, high) = drag_bounds(sliders, slider);
                    sliders
                        .drag
                        .set_drag_value(slider, value.max(low).min(high));
                    limit::drag_step(sliders, slider, || {
                        event::as_still_shift_drag(event.cast_mut(), call)
                    })
                },
            }
        }
    };
    if lifted {
        // SAFETY: a live slider being dragged, on the game thread.
        unsafe { keep_drag_within_limit(sliders, slider) };
    }
    reply
}

/// How the drag of `slider` with `modifier_keys` goes on.
///
/// # Safety
/// `slider` must be a live slider being dragged.
unsafe fn kind_of(
    sliders: &Sliders,
    slider: *const c_void,
    lifted: bool,
    modifier_keys: u16,
) -> Kind {
    if keybinds::KEEP_DRAGGING_SLIDERS.is_held() {
        return Kind::Alt;
    }
    let Some(modes) = DRAG_MODES.get() else {
        return Kind::GameAbsolute;
    };
    // SAFETY: per the contract.
    let value_type = unsafe { sliders.fields.value_type(slider) };
    if !modes.is_absolute(value_type, modifier_keys) {
        return Kind::Relative;
    }
    if !lifted {
        return Kind::GameAbsolute;
    }
    // SAFETY: per the contract.
    let (min, max) = unsafe { sliders.range.get(slider) };
    if slider_math::degenerate(min, max) {
        Kind::Degenerate
    } else {
        Kind::Absolute
    }
}

/// How far a drag of `slider` may go now: the property's limits if the slider's are lifted.
///
/// # Safety
/// `slider` must be a live slider. Game thread only.
unsafe fn drag_bounds(sliders: &Sliders, slider: *const c_void) -> (f32, f32) {
    match property_limits::slider_limit(slider) {
        Some(limit) if sliders.lifted.load(Ordering::Relaxed) => limit,
        // SAFETY: per the contract.
        _ => unsafe { sliders.range.get(slider) },
    }
}

/// Keeps a drag within how far its slider's values go, with the clamp lifted from the game's code:
/// without this the drag would run past the end unseen and moving back would take effect late.
///
/// # Safety
/// `slider` must be a live slider. Game thread only.
unsafe fn keep_drag_within_limit(sliders: &Sliders, slider: *mut c_void) {
    // SAFETY: per the contract.
    unsafe {
        let (min, max) = drag_bounds(sliders, slider);
        let dragged = sliders.drag.drag_value(slider);
        if dragged < min || dragged > max {
            sliders.drag.set_drag_value(slider, dragged.clamp(min, max));
        }
    }
}

/// Keeps the (hidden) cursor of an absolute drag that the game makes in the game's window, or
/// wherever it's confined to, as a single monitor's edges would. (In relative drags the game keeps
/// it over the slider itself.)
fn keep_cursor_in_window() {
    let (Some((x, y)), Some(area)) = (cursor::position(), cursor::window_area()) else {
        return;
    };
    let target = (
        x.clamp(area.left, area.right - 1),
        y.clamp(area.top, area.bottom - 1),
    );
    if target != (x, y) {
        cursor::set_position(target.0, target.1);
    }
}
