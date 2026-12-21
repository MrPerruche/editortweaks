//! What Fast Edit shows as meshes in the world: the face under the mouse or dragged filled with a
//! see-through tint of the accent color, and the push/pull arrow on a face that resizes (see
//! [`super::draw::Drawing::fill`] and [`super::draw::Drawing::arrow`]).
//!
//! Both are procedural meshes (`game::procedural_mesh`) attached to the editor's root component
//! (where the game's center of mass marker is, as the Physics view's arrows:
//! `features/view_modes/physics`), their triangles given in that component's space. Not to the
//! marker's parent: the marker is only made once the Physics view shows it. The fill is in the engine's see-through
//! widget material (`Widget3DPassThrough_Translucent_OneSided`: unlit, translucent, hidden by what's
//! in front of it) with a white texture of ours and the accent color at [`FILL_OPACITY`], each
//! triangle twice (both sides: the material shows one). The arrow is in the marker's own material
//! (`M_CenterOfMass`: unlit, drawn over the bricks), in the accent color, built like the Physics
//! view's; without that material the fill still shows.

use std::sync::{Once, OnceLock};

use brickrust::ue::coreuobject::UObjectBase;

use super::geometry::{self, Vec3};
use crate::features::view_modes::physics::arrows::{self, Arrow};
use crate::game::editor_object::Transform;
use crate::game::mesh_component::MeshComponents;
use crate::game::procedural_mesh::ProceduralMeshes;
use crate::game::reflection::{self, Getter};
use crate::game::textures::Textures;
use crate::game::weak_object::WeakObject;
use crate::math::{self, Quat};
use crate::prelude::*;

/// How much the fill shows (its opacity).
const FILL_OPACITY: f32 = 0.25;
/// The see-through material and its parameters (as `features/references/looks.rs` uses them).
const SEE_THROUGH: &str = "Widget3DPassThrough_Translucent_OneSided";
const SEE_THROUGH_TEXTURE: &str = "SlateUI";
const SEE_THROUGH_TINT: &str = "TintColorAndOpacity";
const SEE_THROUGH_ALPHA_FROM_TEXTURE: &str = "OpacityFromTexture";
/// The center of mass marker's material (`docs/re/physics-centers.md`), found by name while the
/// marker isn't made.
const MARKER_MATERIAL: &str = "M_CenterOfMass";
/// The marker material's colors (as the Physics view sets them).
const MARKER_COLORS: [&str; 2] = ["Color", "ContrastColor"];

/// What the meshes need from the game (after engine init).
struct Kit {
    meshes: MeshComponents,
    procedural: ProceduralMeshes,
    textures: Textures,
    /// `FTransform USceneComponent::K2_GetComponentToWorld() const`.
    to_world: Getter<Transform>,
    /// `USceneComponent* AActor::K2_GetRootComponent() const`.
    root: Getter<*mut UObjectBase>,
    /// Offset of `ABrickEditor::CenterOfMassMeshComponent`.
    marker: usize,
    /// The see-through material.
    see_through: *mut UObjectBase,
}

// SAFETY: reflection records and an engine material living as long as the game; only used on the
// game thread.
unsafe impl Send for Kit {}
unsafe impl Sync for Kit {}

static KIT: OnceLock<Option<Kit>> = OnceLock::new();
static LOG_NO_ROOT: Once = Once::new();

/// What the meshes need, looked for once (after engine init).
fn kit() -> Option<&'static Kit> {
    KIT.get_or_init(|| {
        let found = (|| {
            let class =
                |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
            let scene = class("SceneComponent")?;
            Ok::<_, String>(Kit {
                meshes: MeshComponents::find()?,
                procedural: ProceduralMeshes::find()?,
                textures: Textures::find()?,
                to_world: Getter::find(scene, "K2_GetComponentToWorld", "StructProperty")?,
                root: Getter::find(class("Actor")?, "K2_GetRootComponent", "ObjectProperty")?,
                marker: reflection::field_offset(
                    class("BrickEditor")?,
                    "CenterOfMassMeshComponent",
                    "ObjectProperty",
                    8,
                )?,
                see_through: reflection::find_object(SEE_THROUGH, "MaterialInstanceConstant")
                    .ok_or(format!("material {SEE_THROUGH} not loaded"))?,
            })
        })();
        found
            .map_err(|reason| log!("faces show without a fill or an arrow: {reason}"))
            .ok()
    })
    .as_ref()
}

/// One of our meshes: its component and whether it shows.
#[derive(Default)]
struct Shown {
    component: Option<WeakObject>,
    visible: bool,
}

/// The fill's and the arrow's meshes, and their materials, kept from one frame to the next.
pub struct FaceMeshes {
    fill: Shown,
    arrow: Shown,
    /// The fill's material, the arrow's (if it could be made), and the color they have.
    materials: Option<(WeakObject, Option<WeakObject>, [f32; 3])>,
    /// Making something failed (logged): no more tries.
    failed: bool,
}

// SAFETY: weak pointers to game objects, only used on the game thread.
unsafe impl Send for FaceMeshes {}

/// Triangles for a mesh section, in its component's space.
#[derive(Default)]
struct Triangles {
    positions: Vec<[f32; 3]>,
    corners: Vec<[u32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
}

impl FaceMeshes {
    pub const fn new() -> Self {
        Self {
            fill: Shown {
                component: None,
                visible: false,
            },
            arrow: Shown {
                component: None,
                visible: false,
            },
            materials: None,
            failed: false,
        }
    }

    /// Shows `fills` (polygons, in the world) and `arrows` (in the world) in the editor `editor`,
    /// in `accent` (linear), and hides what isn't asked for.
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    pub unsafe fn show(
        &mut self,
        editor: *mut UObjectBase,
        accent: [f32; 3],
        fills: &[Vec<Vec3>],
        arrows: &[Arrow],
    ) {
        if fills.is_empty() && arrows.is_empty() && !self.fill.visible && !self.arrow.visible {
            return;
        }
        let Some(kit) = kit() else { return };
        // SAFETY: per the contract; the marker and the root are live components if not null.
        unsafe {
            let marker = editor
                .cast::<u8>()
                .add(kit.marker)
                .cast::<*mut UObjectBase>()
                .read();
            let parent = kit.root.call(editor);
            if parent.is_null() {
                LOG_NO_ROOT
                    .call_once(|| log!("faces show without a fill or an arrow: no editor root"));
            }
            let materials = if parent.is_null() || self.failed {
                None
            } else {
                self.materials(kit, editor, marker, accent)
            };
            let Some((fill_material, arrow_material)) = materials else {
                hide(kit, &mut self.fill);
                hide(kit, &mut self.arrow);
                return;
            };
            let to_local = local_space(kit, parent);
            let fill = to_local
                .as_ref()
                .map(|to_local| fill_triangles(fills, to_local));
            let arrow = to_local
                .as_ref()
                .map(|to_local| arrow_triangles(arrows, to_local));
            let wanted = [
                (fill.unwrap_or_default(), Some(fill_material)),
                (arrow.unwrap_or_default(), arrow_material),
            ];
            for (shown, (triangles, material)) in
                [&mut self.fill, &mut self.arrow].into_iter().zip(wanted)
            {
                let Some(material) = material.filter(|_| !triangles.corners.is_empty()) else {
                    hide(kit, shown);
                    continue;
                };
                let component = match shown.component.as_ref().and_then(WeakObject::get_live) {
                    Some(component) => component,
                    None => {
                        let made = kit
                            .meshes
                            .create_of(kit.procedural.class(), parent, [1.0; 3]);
                        let Some(component) = made else {
                            log!("faces show without a fill or an arrow: no mesh could be made");
                            self.failed = true;
                            return;
                        };
                        shown.component = Some(WeakObject::new(component));
                        shown.visible = true;
                        component
                    }
                };
                kit.procedural.set_section(
                    component,
                    &triangles.positions,
                    &triangles.corners,
                    &triangles.normals,
                    &triangles.uvs,
                );
                kit.meshes.set_material(component, 0, material);
                if !shown.visible {
                    kit.meshes.set_visible(component, true);
                    shown.visible = true;
                }
            }
        }
    }

    /// The fill's and the arrow's materials in `accent`: made the first time (the arrow's an
    /// instance of the marker's, `None` if it can't be found), recolored when it changes; `None`
    /// if the fill's can't be made.
    ///
    /// # Safety
    /// `editor` must be the live editor, `marker` null or its live marker. Game thread only.
    unsafe fn materials(
        &mut self,
        kit: &Kit,
        editor: *mut UObjectBase,
        marker: *mut UObjectBase,
        accent: [f32; 3],
    ) -> Option<(*mut UObjectBase, Option<*mut UObjectBase>)> {
        let [r, g, b] = accent;
        // SAFETY: per the contract; the instances are live once made.
        unsafe {
            if let Some((fill, arrow, color)) = &mut self.materials
                && let Some(fill) = fill.get_live()
            {
                let arrow = arrow.as_ref().and_then(WeakObject::get_live);
                if *color != accent {
                    *color = accent;
                    kit.textures
                        .set_color(fill, SEE_THROUGH_TINT, [r, g, b, FILL_OPACITY]);
                    if let Some(arrow) = arrow {
                        for name in MARKER_COLORS {
                            kit.textures.set_color(arrow, name, [r, g, b, 1.0]);
                        }
                    }
                }
                return Some((fill, arrow));
            }
            let fill = kit.textures.instance(editor, kit.see_through);
            let marker_material = if marker.is_null() {
                reflection::find_object(MARKER_MATERIAL, "MaterialInstanceConstant")
                    .unwrap_or(core::ptr::null_mut())
            } else {
                kit.meshes.material(marker, 0)
            };
            let arrow = if marker_material.is_null() {
                log!("push/pull arrows don't show: material {MARKER_MATERIAL} not loaded");
                core::ptr::null_mut()
            } else {
                kit.textures.instance(editor, marker_material)
            };
            let white = model_io::image::Image {
                width: 4,
                height: 4,
                rgba: vec![255; 64],
            }
            .to_png()
            .ok()
            .map(|png| kit.textures.import_buffer(editor, &png))
            .unwrap_or(core::ptr::null_mut());
            if fill.is_null() || white.is_null() {
                log!("faces show without a fill or an arrow: their materials couldn't be made");
                self.failed = true;
                return None;
            }
            kit.textures.set_texture(fill, SEE_THROUGH_TEXTURE, white);
            kit.textures
                .set_scalar(fill, SEE_THROUGH_ALPHA_FROM_TEXTURE, 0.0);
            kit.textures
                .set_color(fill, SEE_THROUGH_TINT, [r, g, b, FILL_OPACITY]);
            let arrow = (!arrow.is_null()).then_some(arrow);
            if let Some(arrow) = arrow {
                for name in MARKER_COLORS {
                    kit.textures.set_color(arrow, name, [r, g, b, 1.0]);
                }
            }
            self.materials = Some((
                WeakObject::new(fill),
                arrow.map(|arrow| WeakObject::new(arrow)),
                accent,
            ));
            Some((fill, arrow))
        }
    }
}

/// Hides `shown`'s mesh.
///
/// # Safety
/// Game thread only.
unsafe fn hide(kit: &Kit, shown: &mut Shown) {
    if !shown.visible {
        return;
    }
    shown.visible = false;
    if let Some(component) = shown.component.as_ref().and_then(WeakObject::get_live) {
        // SAFETY: per the contract; a live component of ours.
        unsafe { kit.meshes.set_visible(component, false) };
    }
}

/// From the world to `parent`'s space (where our meshes are, attached without offset): a point,
/// and a length (its scale's average); `None` if it's scaled to nothing.
struct LocalSpace {
    unturn: Quat,
    translation: Vec3,
    scale: Vec3,
}

impl LocalSpace {
    fn point(&self, point: Vec3) -> [f32; 3] {
        let local = self.unturn.rotate(math::sub(point, self.translation));
        math::narrow(core::array::from_fn(|axis| local[axis] / self.scale[axis]))
    }

    fn length(&self, length: f64) -> f64 {
        length * 3.0 / (self.scale[0] + self.scale[1] + self.scale[2])
    }
}

/// # Safety
/// `parent` must be a live scene component. Game thread only.
unsafe fn local_space(kit: &Kit, parent: *mut UObjectBase) -> Option<LocalSpace> {
    // SAFETY: per the contract.
    let transform = unsafe { kit.to_world.call(parent) };
    let scale = math::widen([transform.scale[0], transform.scale[1], transform.scale[2]]);
    if scale.iter().any(|&scale| scale.abs() < 1e-6) {
        return None;
    }
    let [x, y, z, _] = transform.translation;
    Some(LocalSpace {
        unturn: Quat::widen(transform.rotation).inverse(),
        translation: math::widen([x, y, z]),
        scale,
    })
}

/// `fills` (polygons in the world, each going round its face) as triangles, fanned from each one's
/// first point, on both sides.
fn fill_triangles(fills: &[Vec<Vec3>], to_local: &LocalSpace) -> Triangles {
    let mut triangles = Triangles::default();
    for polygon in fills.iter().filter(|polygon| polygon.len() >= 3) {
        let first = u32::try_from(triangles.positions.len()).unwrap_or(u32::MAX);
        let normal = geometry::normalized(geometry::cross(
            geometry::sub(polygon[1], polygon[0]),
            geometry::sub(polygon[2], polygon[0]),
        ))
        .unwrap_or([0.0, 0.0, 1.0]);
        for &point in polygon {
            triangles.positions.push(to_local.point(point));
            triangles.normals.push(math::narrow(normal));
            triangles.uvs.push([0.0, 0.0]);
        }
        for index in 1..polygon.len() as u32 - 1 {
            let (a, b, c) = (first, first + index, first + index + 1);
            triangles.corners.push([a, b, c]);
            triangles.corners.push([a, c, b]);
        }
    }
    triangles
}

/// `arrows` (in the world) as triangles.
fn arrow_triangles(arrows: &[Arrow], to_local: &LocalSpace) -> Triangles {
    let mut mesh = arrows::Mesh::default();
    for arrow in arrows {
        let local = |point: Vec3| math::widen(to_local.point(point));
        mesh.add(&Arrow {
            tail: local(arrow.tail),
            tip: local(arrow.tip),
            thickness: to_local.length(arrow.thickness),
        });
    }
    Triangles {
        positions: mesh.positions,
        corners: mesh.corners,
        normals: mesh.normals,
        uvs: mesh.uvs,
    }
}
