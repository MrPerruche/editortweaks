//! The vehicle editor's top bar and the dropdowns it opens (the game's input help), where the mod
//! adds a menu of its own (`features::editor_menu`). Found 2026-10-26 in BRMK 1.11.6 (exports,
//! the widgets' Blueprints read with `et.py blueprint`) and game 1.11.7 (build 25831956); see
//! `docs/re/editor-menu.md`.
//!
//! - The top bar is `WBP_BrickEditor_TopDashboard` (a `WBP_Dashboard`, a `UDashboardWidget`; not a
//!   `UEditorDashboardWidget`).
//!   `UDashboardWidget::UpdateDashboard` (reflected) calls three Blueprint events:
//!   `PreUpdateDashboard` (resets the counts of its widgets), `PopulateDashboard` (the Blueprint adds
//!   the File, Modify, Selection and Groups categories with `AddInputHelpCategory`, then the exit
//!   actions) and `PostUpdateDashboard` (pools the widgets it didn't use, finishes the row).
//!   [`InputHelp::populate`] is the C++ stub of the second, which every dashboard's update calls
//!   (`UpdateDashboard` and 10 inlined copies). Its widgets fill a grid `NumColumns` wide, a new
//!   row when one doesn't fit.
//! - A category's button opens the input help on it (`UInputHelpWidget::OpenCategory`, then
//!   `UpdateActions`, [`InputHelp::update_actions`]): the actions bound in the player's input stack
//!   whose rows belong to the category at the top of `InputCategoryStack`, as `FInputActionInfo`s
//!   handed to the Blueprint event `AddCategoriesAndActions(Categories, Actions)`, which shows one
//!   `WBP_InputAction` per action.
//! - Such a widget shows and runs its action through its input component:
//!   `UBaseInputComponent::ExecuteAction(Name, Params)` ([`EXECUTE_ACTION`]) with the mode `Test`
//!   to know whether it's enabled (its result's `State`), `Real` when clicked. An action the
//!   component hasn't bound gets `State` 2 (not `Enabled`), so the widget is greyed out.

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;
use brickrust::ue::tarray::TArray;
use brickrust::ue::uclass::{UClass, UFunction, UStruct};

use crate::framework::sig::{self, CodeShape, FunctionSig};
use crate::game::kismet;
use crate::game::menu::SoftPointer;
use crate::game::reflection::{self, BoolField, Function, Parameters, SingleCall};
use crate::game::text::Text;
use crate::prelude::log;

/// `FBrActionResult UBaseInputComponent::ExecuteAction(const FName& Name, const FBrActionParams&
/// Params)` (BRMK 0x234620, game RVA 0xDDB5F0): finds the action's binding in the component and
/// runs it (or only asks it, in `Test` mode), else returns a result with `State` 2. Every widget
/// of an action calls it: the input help's, the top bar's.
pub const EXECUTE_ACTION: FunctionSig = FunctionSig {
    name: "UBaseInputComponent::ExecuteAction",
    // The binding's delegate: `IsBound()` (vtable +0x30), then picks its object to `Execute`.
    pattern: "ff 50 30 84 c0 74 ?? 39 6b 08 74 05 48 8b 0b eb 03 48 8b cd 48 8b 01",
};

/// The result is returned by value: MSVC passes its address after `this` and returns it.
pub type ExecuteActionFn = unsafe extern "C" fn(
    component: *mut UObjectBase,
    result: *mut u8,
    name: *const FName,
    params: *const u8,
) -> *mut u8;

/// `void UInputHelpWidget::AddCategoriesAndActions(const TArray<UInputCategory*>& Categories, const
/// TArray<FInputActionInfo>& Actions)`: the C++ stub of the Blueprint event, which copies both
/// arrays into the event's parameters and calls it (`ProcessEvent`). `UpdateActions` calls it once
/// it collected a category's actions (game 1.11.8: 0xFD2F90, its only caller 0xF3FE90 + 0x2DB).
pub type AddActionsFn =
    unsafe extern "C" fn(help: *mut UObjectBase, categories: *const u8, actions: *const u8);

/// The game's File category of the editor's top bar (`IC_BrickEditor_File`).
const FILE_CATEGORY: &str = "IC_BrickEditor_File";

/// `void UDashboardWidget::PopulateDashboard()`: the C++ stub of the Blueprint event.
pub type PopulateFn = unsafe extern "C" fn(dashboard: *mut UObjectBase);

/// `void UInputHelpWidget::UpdateActions(bool bForce)`.
pub type UpdateActionsFn = unsafe extern "C" fn(help: *mut UObjectBase, force: bool);

/// `UDashboardWidget::UpdateDashboard()` (game 0xEA88E0, the jump target of its reflected
/// thunk): `PreUpdateDashboard(); PopulateDashboard(); PostUpdateDashboard();`, the last a jump.
const UPDATE_DASHBOARD: CodeShape = CodeShape {
    name: "UDashboardWidget::UpdateDashboard",
    shape: "40 53 48 83 ec 20 48 8b d9 e8 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ?? 48 8b cb 48 83 c4 20 5b e9 ?? ?? ?? ??",
};
/// Where [`UPDATE_DASHBOARD`]'s call of `PopulateDashboard` is.
const POPULATE_CALL: usize = 0x11;

/// The editor's top bar's Blueprint class.
const TOP_BAR_CLASS: &str = "WBP_BrickEditor_TopDashboard_C";
/// The editor's bottom bar's (view mode, mirror mode; more with the input help open).
const BOTTOM_BAR_CLASS: &str = "WBP_BrickEditor_BottomDashboard_C";

/// The top bar, the input help and the editor's actions (after engine init).
pub struct InputHelp {
    /// `PopulateDashboard`'s stub (game 0xFAEB50), to hook.
    pub populate: *const u8,
    /// `UInputHelpWidget::UpdateActions` (game 0xF3ED30), to hook.
    pub update_actions: *const u8,
    /// `AddCategoriesAndActions`' stub ([`AddActionsFn`]), to hook, or why it wasn't found.
    pub add_actions_stub: Result<*const u8, String>,
    /// Offset of the editor's (`ABrickEditor`'s) `InputComponent`, its `UEditorInputComponent`.
    editor_input: usize,
    /// Offset of `UInputHelpWidget::InputCategoryStack` (`TArray<UInputCategory*>`).
    category_stack: usize,
    /// `UInputHelpWidget::AddCategoriesAndActions(const TArray<UInputCategory*>& Categories, const
    /// TArray<FInputActionInfo>& Actions)`.
    add_actions: Function,
    add_categories_param: usize,
    add_actions_param: usize,
    info: InfoLayout,
    params: ParamsLayout,
    /// `EBrActionState::Enabled`.
    enabled: u8,
    /// Offset of `FBrActionResult::State` (a byte).
    state: usize,
    /// `FBrActionResult::bIsActive`: the action's button shows selected. `None` (logged) if not
    /// found.
    active: Option<BoolField>,
    /// How widgets sit in a dashboard's grid, or why that wasn't found.
    grid: Result<Grid, String>,
    /// `UDashboardWidget::UpdateDashboard()`: lists its widgets again.
    update_dashboard: *const UFunction,
    /// What adding an action to a dashboard needs, or why that wasn't found.
    bar_action: Result<BarAction, String>,
}

/// What adding an action of ours to a dashboard needs ([`InputHelp::add_bar_action`]).
struct BarAction {
    /// `UInputActionWidget::SetAction(FName, bool bIsSecondaryAction, UBaseInputComponent*, bool)`,
    /// and its parameters' offsets (the action's name, the component, the last flag).
    set_action: *const UFunction,
    set_name: usize,
    set_component: usize,
    set_update: usize,
    /// No text, for the action's `DisplayInfoOverride`: its row's shows.
    no_text: Text,
    /// A soft pointer to nothing, for the same.
    no_icon: FName,
}

/// A widget's place in a `UGridPanel`.
struct Grid {
    /// Offset of `UWidget::Slot` (`UPanelSlot*`).
    widget_slot: usize,
    /// `UGridSlot`.
    class: *const UStruct,
    /// Offsets of `UGridSlot::Row` and `Column` (`int32`).
    row: usize,
    column: usize,
    /// `UGridSlot::SetColumn(int32 InColumn)`, which moves the widget (setting `Column` doesn't).
    set_column: SingleCall,
    /// Offset of `UGridSlot::ColumnSpan` (`int32`), and `SetColumnSpan(int32 InColumnSpan)`.
    span: usize,
    set_span: SingleCall,
}

/// The kinds of widgets a dashboard has, as its Blueprint's variables: the pool, and how many of it
/// are used so far.
const DASHBOARD_POOLS: [(&str, &str); 5] = [
    ("ActionWidgets", "NumActions"),
    ("SliderWidgets", "NumSliders"),
    ("BorderWidgets", "NumBorders"),
    ("SpacerWidgets", "NumSpacers"),
    ("InputCategoryWidgets", "NumInputCategories"),
];

/// What a dashboard listed up to a moment: how many of each of [`DASHBOARD_POOLS`].
pub struct Listed([usize; DASHBOARD_POOLS.len()]);

// SAFETY: code pointers and reflection records living as long as the game; only used on the game
// thread.
unsafe impl Send for InputHelp {}
unsafe impl Sync for InputHelp {}

/// `FInputActionInfo`: an action as the input help lists it.
struct InfoLayout {
    size: usize,
    /// `InputComponent` (`UBaseInputComponent*`).
    component: usize,
    /// `ActionName` (`FName`).
    name: usize,
}

/// `FBrActionParams`: how an action is run.
struct ParamsLayout {
    /// `Mode` (`EBrActionMode`, a byte).
    mode: usize,
    /// `EBrActionMode::Real`: run it (`Test` only asks whether it would run).
    real: u8,
    /// `AxisValue` (`float`).
    axis: usize,
    secondary: BoolField,
}

/// How an action widget runs an action (see [`InputHelp::params`]).
pub struct Run {
    /// Run, not only asked about.
    pub real: bool,
    /// Its secondary action (e.g. the release of a held one).
    pub secondary: bool,
    /// Its axis value: 0 from a click, not while a widget of an axis is held (run each frame).
    pub axis: f32,
}

impl InputHelp {
    pub fn find() -> Result<Self, String> {
        let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
        let script_struct = |name| {
            reflection::find_object(name, "ScriptStruct")
                .map(|found| found.cast_const().cast::<UStruct>())
                .ok_or(format!("struct {name} not found"))
        };
        let help = class("InputHelpWidget")?;

        let update_dashboard =
            reflection::find_function(class("DashboardWidget")?, "UpdateDashboard")
                .and_then(reflection::parameterless_native)
                .map_err(|reason| format!("UpdateDashboard: {reason}"))?;
        if !UPDATE_DASHBOARD.matches(update_dashboard) {
            return Err(format!("{} changed", UPDATE_DASHBOARD.name));
        }
        // SAFETY: the shape checked covers the call (E8, then its distance from its end).
        let populate = unsafe {
            let distance = update_dashboard
                .add(POPULATE_CALL + 1)
                .cast::<i32>()
                .read_unaligned();
            update_dashboard
                .wrapping_add(POPULATE_CALL + 5)
                .wrapping_offset(distance as isize)
        };
        if !sig::is_function_start(populate) {
            return Err("PopulateDashboard's stub isn't a function".into());
        }

        let update_actions_thunk =
            reflection::native_thunk(reflection::find_function(help, "UpdateActions")?)
                .map_err(|reason| format!("UpdateActions: {reason}"))?;
        let update_actions = *sig::direct_calls(update_actions_thunk)
            .last()
            .filter(|&&target| sig::is_function_start(target))
            .ok_or("UpdateActions' thunk calls no function last")?;

        let add_actions = Function::find(help, "AddCategoriesAndActions")?;
        // SAFETY: a live function record.
        let event_name = unsafe {
            *reflection::struct_name(
                reflection::find_function(help, "AddCategoriesAndActions")?.cast(),
            )
        };
        let add_actions_stub = add_actions_stub(update_actions, event_name);
        let info = script_struct("InputActionInfo")?;
        let params = script_struct("BrActionParams")?;
        let result = script_struct("BrActionResult")?;
        let byte = |name, entry| -> Result<u8, String> {
            u8::try_from(reflection::enum_value(name, entry)?)
                .map_err(|_| format!("{entry}: unexpected value"))
        };
        Ok(Self {
            populate,
            update_actions,
            add_actions_stub,
            editor_input: reflection::field_offset(
                class("BrickEditor")?,
                "InputComponent",
                "ObjectProperty",
                8,
            )?,
            category_stack: reflection::field_offset(
                help,
                "InputCategoryStack",
                "ArrayProperty",
                0x10,
            )?,
            add_categories_param: add_actions.parameter("Categories", "ArrayProperty", 0x10)?,
            add_actions_param: add_actions.parameter("Actions", "ArrayProperty", 0x10)?,
            add_actions,
            info: InfoLayout {
                // SAFETY: a live struct.
                size: unsafe { reflection::struct_size(info) },
                component: reflection::struct_field_offset(
                    info,
                    "InputComponent",
                    "ObjectProperty",
                    8,
                )?,
                name: reflection::struct_field_offset(info, "ActionName", "NameProperty", 8)?,
            },
            params: ParamsLayout {
                mode: reflection::struct_field_offset(params, "Mode", "EnumProperty", 1)?,
                real: byte("EBrActionMode", "EBrActionMode::Real")?,
                axis: reflection::struct_field_offset(params, "AxisValue", "FloatProperty", 4)?,
                secondary: reflection::bool_field(params, "bIsSecondaryAction")?,
            },
            enabled: byte("EBrActionState", "EBrActionState::Enabled")?,
            state: reflection::struct_field_offset(result, "State", "EnumProperty", 1)?,
            active: reflection::bool_field(result, "bIsActive")
                .map_err(|reason| log!("the button of what's on doesn't show selected: {reason}"))
                .ok(),
            grid: Grid::find(),
            update_dashboard: reflection::find_function(
                class("DashboardWidget")?,
                "UpdateDashboard",
            )?,
            bar_action: BarAction::find(),
        })
    }

    /// Whether `dashboard` is the editor's top bar.
    ///
    /// # Safety
    /// `dashboard` must be a live object. Game thread only.
    pub unsafe fn is_top_bar(&self, dashboard: *mut UObjectBase) -> bool {
        // SAFETY: per the contract.
        unsafe { is_of_class(dashboard, TOP_BAR_CLASS) }
    }

    /// Whether `dashboard` is the editor's bottom bar.
    ///
    /// # Safety
    /// As for [`Self::is_top_bar`].
    pub unsafe fn is_bottom_bar(&self, dashboard: *mut UObjectBase) -> bool {
        // SAFETY: per the contract.
        unsafe { is_of_class(dashboard, BOTTOM_BAR_CLASS) }
    }

    /// Has `dashboard` list its widgets again, as the game does when the editor's mode changes.
    ///
    /// # Safety
    /// `dashboard` must be a live dashboard widget, not populating. Game thread only.
    pub unsafe fn update_dashboard(&self, dashboard: *mut UObjectBase) {
        let mut parameters = Parameters::new();
        // SAFETY: per the contract; the function has no parameters (`find` found its native code
        // by that shape).
        unsafe { reflection::call(dashboard, self.update_dashboard, parameters.as_mut_ptr()) };
    }

    /// How many columns `dashboard`'s rows have, all of the same width (6 in the editor's bars).
    ///
    /// # Safety
    /// `dashboard` must be a live dashboard widget. Game thread only.
    pub unsafe fn columns(&self, dashboard: *mut UObjectBase) -> Result<i32, String> {
        // SAFETY: per the contract.
        unsafe {
            let class = reflection::class_of(dashboard.cast());
            Ok(int_variable(dashboard, class, "NumColumns")?.read())
        }
    }

    /// Has `dashboard` list what comes next in rows of `columns` columns.
    ///
    /// # Safety
    /// As for [`Self::end_row`], between two rows.
    pub unsafe fn set_columns(
        &self,
        dashboard: *mut UObjectBase,
        columns: i32,
    ) -> Result<(), String> {
        // SAFETY: per the contract.
        unsafe {
            let class = reflection::class_of(dashboard.cast());
            int_variable(dashboard, class, "NumColumns")?.write(columns);
        }
        Ok(())
    }

    /// What `dashboard` listed so far.
    ///
    /// # Safety
    /// `dashboard` must be a live dashboard widget, populating. Game thread only.
    pub unsafe fn listed(&self, dashboard: *mut UObjectBase) -> Result<Listed, String> {
        let mut counts = [0; DASHBOARD_POOLS.len()];
        // SAFETY: per the contract.
        unsafe {
            let class = reflection::class_of(dashboard.cast());
            for (count, (_, used)) in counts.iter_mut().zip(DASHBOARD_POOLS) {
                let used = int_variable(dashboard, class, used)?.read();
                *count = usize::try_from(used).unwrap_or(0);
            }
        }
        Ok(Listed(counts))
    }

    /// Gives what `dashboard` listed after `since` a grid of `times` more columns: each widget keeps
    /// its place and width.
    ///
    /// # Safety
    /// As for [`Self::listed`].
    pub unsafe fn widen_columns(
        &self,
        dashboard: *mut UObjectBase,
        since: &Listed,
        times: i32,
    ) -> Result<(), String> {
        let grid = self.grid.as_ref().map_err(Clone::clone)?;
        // SAFETY: per the contract; the pools hold the dashboard's live widgets, the used ones in
        // its grid.
        unsafe {
            let class = reflection::class_of(dashboard.cast());
            for ((pool, used), &before) in DASHBOARD_POOLS.iter().zip(&since.0) {
                let widgets = used_widgets(dashboard, class, pool, used)?;
                for &widget in widgets.iter().skip(before) {
                    if let Some(slot) = grid.slot(widget) {
                        let column = grid.place(slot).1;
                        let span = slot.cast::<u8>().add(grid.span).cast::<i32>().read();
                        grid.set_column.call(slot, column * times);
                        grid.set_span.call(slot, span * times);
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds nothing to `dashboard`, `span` columns wide: what's next goes further right.
    ///
    /// # Safety
    /// As for [`Self::end_row`].
    pub unsafe fn add_blank(&self, dashboard: *mut UObjectBase, span: i32) -> Result<(), String> {
        let bar = self.bar_action.as_ref().map_err(Clone::clone)?;
        // SAFETY: per the contract; each parameter goes to its reflected offset. The text is only
        // read (a shallow copy of ours, which lives for the whole game).
        unsafe {
            let class = reflection::class_of(dashboard.cast()).cast::<UClass>();
            let add = Function::find(class, "AddBorder")?;
            let mut parameters = Parameters::new();
            let text = add.parameter("Text", "TextProperty", 0x18)?;
            core::ptr::copy_nonoverlapping(
                &raw const bar.no_text,
                parameters.as_mut_ptr().add(text).cast(),
                1,
            );
            // Whether the input help is open or not.
            for shown in ["bInputHelpVisible", "bNonInputHelpVisible"] {
                reflection::put(
                    &mut parameters,
                    add.parameter(shown, "BoolProperty", 1)?,
                    true,
                );
            }
            reflection::put(
                &mut parameters,
                add.parameter("ColumnSpan", "IntProperty", 4)?,
                span,
            );
            add.call(dashboard, &mut parameters);
        }
        Ok(())
    }

    /// Ends `dashboard`'s row: what's added next goes on a new one, after a thin space with
    /// `spacer`. The columns left in the row are filled with an empty border.
    ///
    /// # Safety
    /// `dashboard` must be a live dashboard widget, populating. Game thread only.
    pub unsafe fn end_row(&self, dashboard: *mut UObjectBase, spacer: bool) -> Result<(), String> {
        // SAFETY: per the contract; the parameter goes to its reflected offset.
        unsafe {
            let class = reflection::class_of(dashboard.cast()).cast::<UClass>();
            let start = Function::find(class, "StartNextRow")?;
            let mut parameters = Parameters::new();
            reflection::put(
                &mut parameters,
                start.parameter("bAddSpacer", "BoolProperty", 1)?,
                spacer,
            );
            start.call(dashboard, &mut parameters);
        }
        Ok(())
    }

    /// Has what's added next to `dashboard` carry on the row it just ended, right after the last
    /// button, instead of starting a new one. Does nothing if its row isn't ended or is full.
    ///
    /// `WBP_Dashboard.StartNextRow` ends a row by filling it with an empty border and counting one
    /// more row. Counting both back undoes it: the border is in its pool again, for the end of the
    /// row, now further right.
    ///
    /// # Safety
    /// `dashboard` must be a live dashboard widget, populating. Game thread only.
    pub unsafe fn reopen_row(&self, dashboard: *mut UObjectBase) -> Result<(), String> {
        let grid = self.grid.as_ref().map_err(Clone::clone)?;
        // SAFETY: per the contract; the variables are the dashboard's, checked by kind, and the
        // pool's used widgets are live, in its grid.
        unsafe {
            let class = reflection::class_of(dashboard.cast());
            let variable = |name| int_variable(dashboard, class, name);
            let (current_row, current_column) =
                (variable("CurrentRow")?, variable("CurrentColumn")?);
            let (columns, borders) = (variable("NumColumns")?.read(), variable("NumBorders")?);
            let wants_spacer = reflection::bool_field(class, "bWantsSpacer")?;
            let last = used_widgets(dashboard, class, "BorderWidgets", "NumBorders")?
                .last()
                .and_then(|&border| grid.slot(border));
            let Some(slot) = last.filter(|_| current_column.read() == 0) else {
                return Ok(());
            };
            let (row, column) = grid.place(slot);
            let span = slot.cast::<u8>().add(grid.span).cast::<i32>().read();
            let fills_last_row =
                row == current_row.read() - 1 && column > 0 && column + span == columns;
            if fills_last_row {
                borders.write(borders.read() - 1);
                current_row.write(row);
                current_column.write(column);
                // Asked for at the row's end, added with the next widget.
                wants_spacer.set(dashboard.cast(), false);
            }
        }
        Ok(())
    }

    /// Adds the action `name` to `dashboard`, run through `component`, `span` columns wide: in the
    /// current row if that many are left there, else on a new one (0: the row's whole width, so on
    /// a row of its own).
    /// `WBP_Dashboard.AddAction` as a dashboard's Blueprint calls it, its text and no key shown,
    /// then `SetAction` again: without a component the widget looks for one binding the action, and
    /// none binds ours.
    ///
    /// # Safety
    /// `dashboard` must be a live dashboard widget, populating; `component` a live input component
    /// and `name` an input table's row. Game thread only.
    pub unsafe fn add_bar_action(
        &self,
        dashboard: *mut UObjectBase,
        component: *mut UObjectBase,
        name: FName,
        span: i32,
    ) -> Result<(), String> {
        let bar = self.bar_action.as_ref().map_err(Clone::clone)?;
        // SAFETY: per the contract; each parameter goes to its reflected offset, checked by kind and
        // size. The display info is only read (shallow copies of our text and path, which live for
        // the whole game): `ProcessEvent` doesn't destroy a caller's parameters.
        unsafe {
            let class = reflection::class_of(dashboard.cast()).cast::<UClass>();
            let add = Function::find(class, "AddAction")?;
            let mut parameters = Parameters::new();
            reflection::put(
                &mut parameters,
                add.parameter("ActionName", "NameProperty", 8)?,
                name,
            );
            reflection::put(
                &mut parameters,
                add.parameter("ColumnSpan", "IntProperty", 4)?,
                span,
            );
            reflection::put(
                &mut parameters,
                add.parameter("bShowText", "BoolProperty", 1)?,
                true,
            );
            let info = reflection::find_property(
                reflection::find_function(class, "AddAction")?.cast(),
                "DisplayInfoOverride",
            );
            if info.is_null() || !reflection::is_kind(info, "StructProperty") {
                return Err("AddAction: no DisplayInfoOverride".into());
            }
            let info_offset = (*info).offset_internal as usize;
            let info_type = reflection::struct_type(info);
            let text = reflection::struct_field_offset(info_type, "Name", "TextProperty", 0x18)?;
            let icon = reflection::struct_field_offset(
                info_type,
                "IconTexture",
                "SoftObjectProperty",
                0x28,
            )?;
            let base = parameters.as_mut_ptr().add(info_offset);
            core::ptr::copy_nonoverlapping(&raw const bar.no_text, base.add(text).cast(), 1);
            base.add(icon)
                .cast::<SoftPointer>()
                .write_unaligned(SoftPointer::new(bar.no_icon));
            let result = add.parameter("ReturnValue", "ObjectProperty", 8)?;
            add.call(dashboard, &mut parameters);
            let widget: *mut UObjectBase = reflection::take(&parameters, result);
            if widget.is_null() {
                return Err("AddAction: no widget".into());
            }
            let mut parameters = Parameters::new();
            reflection::put(&mut parameters, bar.set_name, name);
            reflection::put(&mut parameters, bar.set_component, component);
            reflection::put(&mut parameters, bar.set_update, true);
            reflection::call(widget, bar.set_action, parameters.as_mut_ptr());
        }
        Ok(())
    }

    /// The editor's input component, if it has one.
    ///
    /// # Safety
    /// `editor` must be a live `ABrickEditor`. Game thread only.
    pub unsafe fn editor_input(&self, editor: *mut UObjectBase) -> Option<*mut UObjectBase> {
        // SAFETY: per the contract; the field is an object pointer of editors.
        let input = unsafe {
            editor
                .cast::<u8>()
                .add(self.editor_input)
                .cast::<*mut UObjectBase>()
                .read()
        };
        (!input.is_null()).then_some(input)
    }

    /// Adds a button opening `category` to `dashboard` (`AddInputHelpCategory`, a Blueprint
    /// function of its class), as its Blueprint adds the game's, on the same row.
    ///
    /// # Safety
    /// `dashboard` must be a live dashboard widget, `category` a live input category. Game thread
    /// only, while the dashboard populates (between its pre- and post-update).
    pub unsafe fn add_category(
        &self,
        dashboard: *mut UObjectBase,
        category: *mut UObjectBase,
    ) -> Result<(), String> {
        // SAFETY: per the contract; the class is the dashboard's (a Blueprint class), and the
        // parameter is written at its reflected offset.
        unsafe {
            self.make_room(dashboard)?;
            let class = reflection::class_of(dashboard.cast()).cast::<UClass>();
            let function: *const UFunction =
                reflection::find_function(class, "AddInputHelpCategory")?;
            if !Parameters::fit(function) {
                return Err("AddInputHelpCategory: too many parameters".into());
            }
            let offset = reflection::parameter_offset(
                function,
                "AddInputHelpCategory",
                "InCategory",
                "ObjectProperty",
                8,
            )?;
            let mut parameters = Parameters::new();
            reflection::put(&mut parameters, offset, category);
            reflection::call(dashboard, function, parameters.as_mut_ptr());
        }
        Ok(())
    }

    /// Makes room for one more column on `dashboard`'s row, which its Blueprint sized for its own
    /// widgets: a widget past its `NumColumns` would start a new row (`AddContentWidget`). Its width
    /// (`NumColumns` times 64) is set by its `PreConstruct`, run again for it. Only the first time:
    /// then the row has room.
    ///
    /// # Safety
    /// As for [`Self::add_category`].
    unsafe fn make_room(&self, dashboard: *mut UObjectBase) -> Result<(), String> {
        // SAFETY: per the contract; both are `int32` variables of the dashboard's Blueprint.
        unsafe {
            let class = reflection::class_of(dashboard.cast());
            let columns = int_variable(dashboard, class, "NumColumns")?;
            let used = int_variable(dashboard, class, "CurrentColumn")?.read();
            if used < columns.read() {
                return Ok(());
            }
            columns.write(used + 1);
            let construct = reflection::find_function(class.cast(), "PreConstruct")?;
            if !Parameters::fit(construct) {
                return Err("PreConstruct: too many parameters".into());
            }
            // `IsDesignTime` false.
            let mut parameters = Parameters::new();
            reflection::call(dashboard, construct, parameters.as_mut_ptr());
        }
        Ok(())
    }

    /// Moves the category button [`Self::add_category`] just added to `dashboard` before the
    /// actions on its row (the top bar's exit buttons), which move one column right. A dashboard's
    /// Blueprint adds its categories first, so only actions sit between.
    ///
    /// # Safety
    /// As for [`Self::add_category`], right after it.
    pub unsafe fn move_before_actions(&self, dashboard: *mut UObjectBase) -> Result<(), String> {
        let grid = self.grid.as_ref().map_err(Clone::clone)?;
        // SAFETY: per the contract; the widgets are the dashboard's, alive while it is.
        unsafe {
            let class = reflection::class_of(dashboard.cast());
            let categories = used_widgets(
                dashboard,
                class,
                "InputCategoryWidgets",
                "NumInputCategories",
            )?;
            let actions = used_widgets(dashboard, class, "ActionWidgets", "NumActions")?;
            let ours = categories
                .last()
                .and_then(|&widget| grid.slot(widget))
                .ok_or("its button isn't in the grid")?;
            let (row, column) = grid.place(ours);
            let before: Vec<_> = actions
                .iter()
                .filter_map(|&widget| grid.slot(widget))
                .filter(|&slot| {
                    let (other_row, other_column) = grid.place(slot);
                    other_row == row && other_column < column
                })
                .collect();
            let Some(first) = before.iter().map(|&slot| grid.place(slot).1).min() else {
                return Ok(());
            };
            for slot in before {
                grid.set_column.call(slot, grid.place(slot).1 + 1);
            }
            grid.set_column.call(ours, first);
        }
        Ok(())
    }

    /// How many action widgets `help` shows: its Blueprint's `ActionWidgets` (pooled down to the
    /// count of actions at each `AddCategoriesAndActions`), if found.
    ///
    /// # Safety
    /// `help` must be a live input help widget. Game thread only.
    pub unsafe fn shown_action_count(&self, help: *mut UObjectBase) -> Option<i32> {
        // SAFETY: per the contract; the property is the widget class's own, checked to be an
        // array.
        unsafe {
            let property =
                reflection::find_property(reflection::class_of(help.cast()), "ActionWidgets");
            if property.is_null() || !reflection::is_kind(property, "ArrayProperty") {
                return None;
            }
            let widgets = &*help
                .cast::<u8>()
                .add((*property).offset_internal as usize)
                .cast::<TArray<*mut UObjectBase>>();
            Some(widgets.num)
        }
    }

    /// The category `help` shows (the top of its stack), if any.
    ///
    /// # Safety
    /// `help` must be a live input help widget. Game thread only.
    pub unsafe fn shown_category(&self, help: *mut UObjectBase) -> Option<*mut UObjectBase> {
        // SAFETY: per the contract; the field is an array of category pointers.
        unsafe {
            let stack = &*help
                .cast::<u8>()
                .add(self.category_stack)
                .cast::<TArray<*mut UObjectBase>>();
            if stack.num <= 0 || stack.data.is_null() {
                return None;
            }
            let top = stack.data.add(stack.num as usize - 1).read();
            (!top.is_null()).then_some(top)
        }
    }

    /// Shows the actions `actions` in `help`, run through `component`, in place of what it shows.
    ///
    /// # Safety
    /// `help` must be a live input help widget, `component` a live input component, `actions`
    /// valid names. Game thread only.
    pub unsafe fn show_actions(
        &self,
        help: *mut UObjectBase,
        component: *mut UObjectBase,
        actions: &[FName],
    ) -> Result<(), String> {
        // The Blueprint only reads the arrays (const references): ours, borrowed for the call.
        let mut infos = vec![0u8; self.info.size * actions.len()];
        for (index, name) in actions.iter().enumerate() {
            let info = &mut infos[index * self.info.size..];
            // SAFETY: both fields lie within the info (reflected offsets and sizes).
            unsafe {
                info.as_mut_ptr()
                    .add(self.info.component)
                    .cast::<*mut UObjectBase>()
                    .write_unaligned(component);
                info.as_mut_ptr()
                    .add(self.info.name)
                    .cast::<FName>()
                    .write_unaligned(*name);
            }
        }
        let array = RawArray {
            data: infos.as_mut_ptr(),
            num: actions.len() as i32,
            max: actions.len() as i32,
        };
        let mut parameters = Parameters::new();
        // SAFETY: per the contract; the arrays are written at their reflected offsets, the
        // categories' empty (all zeros), and outlive the call.
        unsafe {
            let no_categories = RawArray {
                data: core::ptr::null_mut(),
                num: 0,
                max: 0,
            };
            reflection::put(&mut parameters, self.add_categories_param, no_categories);
            reflection::put(&mut parameters, self.add_actions_param, array);
            // The Blueprint's (`WBP_InputHelp`): the C++ class only declares the event.
            self.add_actions.call_event(help, &mut parameters)
        }
    }

    /// Whether `help` shows the game's File category.
    ///
    /// # Safety
    /// `help` must be a live input help widget. Game thread only.
    pub unsafe fn shows_file(&self, help: *mut UObjectBase) -> bool {
        // SAFETY: per the contract; the category is a live object.
        unsafe {
            self.shown_category(help).is_some_and(|category| {
                reflection::name_is(&(*category).name_private, FILE_CATEGORY)
            })
        }
    }

    /// The action names in `actions` (a `const TArray<FInputActionInfo>&` given to
    /// [`AddActionsFn`]), in order.
    ///
    /// # Safety
    /// `actions` must point to a live array of action infos. Game thread only.
    pub unsafe fn action_names(&self, actions: *const u8) -> Vec<FName> {
        // SAFETY: per the contract; each info is `info.size` bytes, its name at its reflected offset.
        unsafe {
            let array = actions.cast::<RawArray>().read();
            if array.data.is_null() || array.num <= 0 {
                return Vec::new();
            }
            (0..array.num as usize)
                .map(|index| {
                    array
                        .data
                        .add(index * self.info.size + self.info.name)
                        .cast::<FName>()
                        .read_unaligned()
                })
                .collect()
        }
    }

    /// `actions` (as for [`Self::action_names`]) with infos for `ours` inserted before the info at
    /// `at` (or at the end), run through `component`: the bytes of a new info array, for
    /// [`InfoArray::new`].
    ///
    /// # Safety
    /// As for [`Self::action_names`]; `component` must be a live input component.
    pub unsafe fn insert_actions(
        &self,
        actions: *const u8,
        at: usize,
        component: *mut UObjectBase,
        ours: &[FName],
    ) -> InfoArray {
        let size = self.info.size;
        // SAFETY: per the contract; the game's infos are copied as plain bytes (a component
        // pointer, a name and a flag: nothing owned), ours made as in `show_actions`.
        unsafe {
            let array = actions.cast::<RawArray>().read();
            let count = if array.data.is_null() {
                0
            } else {
                array.num.max(0) as usize
            };
            let game = core::slice::from_raw_parts(array.data.cast_const(), count * size);
            let at = at.min(count);
            let mut bytes = Vec::with_capacity((count + ours.len()) * size);
            bytes.extend_from_slice(&game[..at * size]);
            for name in ours {
                let start = bytes.len();
                bytes.resize(start + size, 0);
                let info = bytes[start..].as_mut_ptr();
                info.add(self.info.component)
                    .cast::<*mut UObjectBase>()
                    .write_unaligned(component);
                info.add(self.info.name)
                    .cast::<FName>()
                    .write_unaligned(*name);
            }
            bytes.extend_from_slice(&game[at * size..]);
            InfoArray {
                count: (count + ours.len()) as i32,
                bytes,
                header: RawArray {
                    data: core::ptr::null_mut(),
                    num: 0,
                    max: 0,
                },
            }
        }
    }

    /// How `params` (an `FBrActionParams` given to [`EXECUTE_ACTION`]) runs its action.
    ///
    /// # Safety
    /// `params` must point to a valid `FBrActionParams`.
    pub unsafe fn params(&self, params: *const u8) -> Run {
        // SAFETY: per the contract; both fields lie within it (reflected offsets).
        unsafe {
            Run {
                real: params.add(self.params.mode).read() == self.params.real,
                secondary: self.params.secondary.get(params),
                axis: params.add(self.params.axis).cast::<f32>().read_unaligned(),
            }
        }
    }

    /// Makes `result` (an `FBrActionResult` [`EXECUTE_ACTION`] returned) say the action is
    /// enabled, and with `active` that it's on now: its button shows selected.
    ///
    /// # Safety
    /// `result` must point to a valid `FBrActionResult`.
    pub unsafe fn enable(&self, result: *mut u8, active: bool) {
        // SAFETY: per the contract; the state is a byte enum at its reflected offset, the flag one
        // of the result's.
        unsafe {
            result.add(self.state).write(self.enabled);
            if let Some(field) = self.active.as_ref().filter(|_| active) {
                field.set(result, true);
            }
        };
    }
}

impl BarAction {
    fn find() -> Result<Self, String> {
        let widget = reflection::find_class("InputActionWidget")
            .ok_or("class InputActionWidget not found")?;
        let set_action = reflection::find_function(widget, "SetAction")?;
        // SAFETY: a live function record; its parameters in order, whatever they're called.
        let (set_name, set_component, set_update) = unsafe {
            let parameters: Vec<_> = reflection::properties(set_action.cast()).collect();
            match parameters[..] {
                [name, secondary, component, update]
                    if reflection::is_kind(name, "NameProperty")
                        && reflection::is_kind(secondary, "BoolProperty")
                        && reflection::is_kind(component, "ObjectProperty")
                        && reflection::is_kind(update, "BoolProperty")
                        && Parameters::fit(set_action) =>
                {
                    (
                        (*name).offset_internal as usize,
                        (*component).offset_internal as usize,
                        (*update).offset_internal as usize,
                    )
                }
                _ => return Err("SetAction: unexpected parameters".into()),
            }
        };
        Ok(Self {
            set_action,
            set_name,
            set_component,
            set_update,
            no_text: kismet::string_to_text("")?,
            // `None` is the name of index 0 (and what `string_to_name` fails with).
            no_icon: FName::default(),
        })
    }
}

/// Whether `object`'s class or one of its parents is called `name`.
///
/// # Safety
/// `object` must be a live object. Game thread only.
unsafe fn is_of_class(object: *mut UObjectBase, name: &'static str) -> bool {
    // SAFETY: per the contract.
    unsafe { reflection::with_parents(reflection::class_of(object.cast())) }
        // SAFETY: classes of a live object.
        .any(|class| unsafe { reflection::name_is(reflection::struct_name(class), name) })
}

/// The `int32` variable `name` of `object`, whose class is `class`.
///
/// # Safety
/// `object` must be a live object of `class`, and stay alive while the pointer is used.
unsafe fn int_variable(
    object: *mut UObjectBase,
    class: *const UStruct,
    name: &'static str,
) -> Result<*mut i32, String> {
    // SAFETY: per the contract; the property is the class's, checked to be an `int32`.
    unsafe {
        let property = reflection::find_property(class, name);
        if property.is_null() || !reflection::is_kind(property, "IntProperty") {
            return Err(format!("variable {name} not found"));
        }
        Ok(object
            .cast::<u8>()
            .add((*property).offset_internal as usize)
            .cast())
    }
}

/// The widgets `object` (a dashboard) uses of its pool `array`: the first `count` (both variables
/// of its Blueprint; widgets past the count are pooled at the end of its update).
///
/// # Safety
/// `object` must be a live object of `class`. The widgets live while it does.
unsafe fn used_widgets(
    object: *mut UObjectBase,
    class: *const UStruct,
    array: &'static str,
    count: &'static str,
) -> Result<Vec<*mut UObjectBase>, String> {
    // SAFETY: per the contract; the property is the class's, checked to be an array (of widget
    // pointers, as the Blueprint declares it).
    unsafe {
        let used = int_variable(object, class, count)?.read();
        let property = reflection::find_property(class, array);
        if property.is_null() || !reflection::is_kind(property, "ArrayProperty") {
            return Err(format!("variable {array} not found"));
        }
        let widgets = &*object
            .cast::<u8>()
            .add((*property).offset_internal as usize)
            .cast::<TArray<*mut UObjectBase>>();
        if widgets.data.is_null() {
            return Ok(Vec::new());
        }
        let shown = used.clamp(0, widgets.num.max(0)) as usize;
        Ok(core::slice::from_raw_parts(widgets.data, shown)
            .iter()
            .copied()
            .filter(|widget| !widget.is_null())
            .collect())
    }
}

impl Grid {
    fn find() -> Result<Self, String> {
        let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
        let grid_slot = class("GridSlot")?;
        Ok(Self {
            widget_slot: reflection::field_offset(class("Widget")?, "Slot", "ObjectProperty", 8)?,
            class: grid_slot.cast(),
            row: reflection::field_offset(grid_slot, "Row", "IntProperty", 4)?,
            column: reflection::field_offset(grid_slot, "Column", "IntProperty", 4)?,
            set_column: SingleCall::find(grid_slot, "SetColumn", "InColumn", "IntProperty", 4)?,
            span: reflection::field_offset(grid_slot, "ColumnSpan", "IntProperty", 4)?,
            set_span: SingleCall::find(
                grid_slot,
                "SetColumnSpan",
                "InColumnSpan",
                "IntProperty",
                4,
            )?,
        })
    }

    /// `widget`'s grid slot, if it's in a grid.
    ///
    /// # Safety
    /// `widget` must be a live widget.
    unsafe fn slot(&self, widget: *mut UObjectBase) -> Option<*mut UObjectBase> {
        // SAFETY: per the contract; `Slot` is an object pointer of widgets, checked to be a grid
        // slot before use.
        unsafe {
            let slot = widget
                .cast::<u8>()
                .add(self.widget_slot)
                .cast::<*mut UObjectBase>()
                .read();
            (!slot.is_null() && reflection::is_a(slot, self.class)).then_some(slot)
        }
    }

    /// `slot`'s row and column.
    ///
    /// # Safety
    /// `slot` must be a live grid slot.
    unsafe fn place(&self, slot: *mut UObjectBase) -> (i32, i32) {
        // SAFETY: per the contract; both are `int32` fields at their reflected offsets.
        unsafe {
            let field = |offset| slot.cast::<u8>().add(offset).cast::<i32>().read();
            (field(self.row), field(self.column))
        }
    }
}

/// A `TArray` of structs whose size is known at run time.
#[repr(C)]
struct RawArray {
    data: *mut u8,
    num: i32,
    max: i32,
}

/// An array of action infos of ours ([`InputHelp::insert_actions`]), for a function that only
/// reads it (a `const TArray<FInputActionInfo>&`): it stays ours, never resized or freed by the
/// game.
pub struct InfoArray {
    bytes: Vec<u8>,
    count: i32,
    header: RawArray,
}

impl InfoArray {
    /// The array, as a `const TArray<FInputActionInfo>&`, while `self` lives unmoved.
    pub fn as_array(&mut self) -> *const u8 {
        self.header = RawArray {
            data: self.bytes.as_mut_ptr(),
            num: self.count,
            max: self.count,
        };
        (&raw const self.header).cast()
    }
}

/// Finds `AddCategoriesAndActions`' stub among `update_actions`' calls: the function that reads
/// the event's name `event` (a static `FName`, `mov rdx, [rip + disp32]` before
/// `FindFunctionChecked`) from the exe's data. Names are compared by their numbers only, so other
/// data read as a name is never looked up. After engine init (the name is made when the game
/// starts).
fn add_actions_stub(update_actions: *const u8, event: FName) -> Result<*const u8, String> {
    sig::direct_calls_in_all_parts(update_actions)
        .into_iter()
        .filter(|&target| sig::is_function_start(target))
        .find(|&target| {
            sig::rip_loads(target).into_iter().any(|name| {
                // SAFETY: `rip_loads` only gives addresses of 8 readable bytes in the exe's data.
                let name = unsafe { name.cast::<FName>().read_unaligned() };
                name.comparison_index == event.comparison_index && name.number == event.number
            })
        })
        .ok_or_else(|| "AddCategoriesAndActions' stub isn't called by UpdateActions".into())
}
