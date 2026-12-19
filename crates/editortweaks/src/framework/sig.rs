//! Locating game functions by byte pattern, robustly.
//!
//! A [`FunctionSig`] pattern may match anywhere *inside* the function: the function's start is
//! then looked up in the exe's unwind table (`.pdata`), which lists every non-leaf function.
//! So code added before the pattern in a game update doesn't break it, unlike "match + offset".
//! Patterns must match exactly once; `et.py sigcheck` checks them against a new game build.
//! A [`StringRefSig`] finds a function by a string constant it uses instead, a [`CodeShape`]
//! checks a leaf function found another way (they aren't in `.pdata`), an [`InnerShape`] finds code
//! inside a function, and a [`VtableSig`] finds a C++ class's virtual function table by the type
//! name it reports.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use memchr::memmem;

use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

use crate::framework::timings;

/// A byte pattern identifying one function in the game exe, e.g. `"48 8b ?? 0f 2f"`.
/// Keep the `name: "...", pattern: "..."` shape: `et.py sigcheck` parses these declarations.
pub struct FunctionSig {
    pub name: &'static str,
    pub pattern: &'static str,
}

/// Where a [`FunctionSig`] matched.
#[derive(Clone, Copy, Debug)]
pub struct SigMatch {
    /// The first byte of the match, e.g. to read an offset from the matched code.
    pub address: *const u8,
    /// The start of the function containing it.
    pub function: *const u8,
}

// SAFETY: addresses in the game exe, which stays mapped and unchanged while the game runs.
unsafe impl Send for SigMatch {}

impl FunctionSig {
    /// Address of the function containing the pattern's single match.
    pub fn resolve(&self) -> Result<*const u8, String> {
        self.locate().map(|found| found.function)
    }

    /// The pattern's single match and the function containing it. Scans the game's code (tens of
    /// milliseconds) the first time only, so features may locate their signatures when needed.
    pub fn locate(&self) -> Result<SigMatch, String> {
        /// Each signature's result, by name and pattern.
        type Located = HashMap<(&'static str, &'static str), Result<SigMatch, String>>;
        static LOCATED: LazyLock<Mutex<Located>> = LazyLock::new(Default::default);
        let key = (self.name, self.pattern);
        let located = || LOCATED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = located().get(&key) {
            return found.clone();
        }
        let found = self.scan();
        located().insert(key, found.clone());
        found
    }

    fn scan(&self) -> Result<SigMatch, String> {
        let _span = timings::span("sig::FunctionSig::scan");
        let pattern = parse_pattern(self.pattern).map_err(|e| format!("{}: {e}", self.name))?;
        let image = GameImage::get();
        let mut matches = image
            .code_sections()
            .flat_map(|code| find_all(code, &pattern));
        let first = matches
            .next()
            .ok_or_else(|| format!("{}: pattern not found", self.name))?;
        if matches.next().is_some() {
            return Err(format!("{}: pattern matches more than once", self.name));
        }
        let rva = image.rva_of(first);
        let start = image.function_containing(rva).ok_or_else(|| {
            format!(
                "{}: match at RVA 0x{rva:X} isn't inside a known function",
                self.name
            )
        })?;
        Ok(SigMatch {
            address: first,
            // SAFETY: `start` is an RVA from the image's own exception directory.
            function: unsafe { image.base.add(start as usize) },
        })
    }
}

/// The one game function loading the address of a UTF-16 string constant, e.g. a string table key
/// it looks up (`TEXT("Name_ViewMode_Default")`). Keys rarely change between game versions, unlike
/// code, so this survives updates better than a byte pattern. Every reference must be in a single
/// function. Keep the `name: "...", text: "..."` shape: `et.py sigcheck` parses these declarations.
pub struct StringRefSig {
    pub name: &'static str,
    pub text: &'static str,
}

impl StringRefSig {
    pub fn resolve(&self) -> Result<*const u8, String> {
        let _span = timings::span("sig::StringRefSig::resolve");
        let image = GameImage::get();
        let needle: Vec<Option<u8>> = self
            .text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .map(Some)
            .collect();
        let strings: Vec<u32> = image
            .data_sections()
            .flat_map(|data| find_all(data, &needle))
            .map(|found| image.rva_of(found))
            .filter(|rva| rva % 2 == 0)
            .collect();
        if strings.is_empty() {
            return Err(format!("{}: string \"{}\" not found", self.name, self.text));
        }
        let functions = image
            .functions_loading(&strings)
            .map_err(|reason| format!("{}: {reason}", self.name))?;
        match functions[..] {
            // SAFETY: an RVA from the image's own exception directory.
            [function] => Ok(unsafe { image.base.add(function as usize) }),
            [] => Err(format!(
                "{}: string \"{}\" not referenced",
                self.name, self.text
            )),
            _ => Err(format!(
                "{}: string \"{}\" referenced by {} functions",
                self.name,
                self.text,
                functions.len()
            )),
        }
    }
}

/// The virtual function table of the game's C++ class `type_name`, found by that name: classes
/// that know their type name (e.g. brick properties, `"FBoolBrickProperty"`) return it from their
/// first virtual functions, which load it as an ASCII string. A match is a table of exactly `length`
/// functions whose entries 0, 2 and 3 all load the name (a subclass overrides them with its own
/// name, so it doesn't match unless it adds nothing). The compiler may keep identical copies of a
/// class's table, so there can be several matches. Keep the `name: "...", type_name: "...",
/// length: N` shape: `et.py sigcheck` parses these declarations.
pub struct VtableSig {
    pub name: &'static str,
    pub type_name: &'static str,
    pub length: usize,
}

impl VtableSig {
    /// Every table matching, in the order they lie in the exe.
    pub fn resolve(&self) -> Result<Vec<*const *const u8>, String> {
        let _span = timings::span("sig::VtableSig::resolve");
        let image = GameImage::get();
        let needle: Vec<Option<u8>> = self.type_name.bytes().chain([0]).map(Some).collect();
        let strings: Vec<u32> = image
            .data_sections()
            .flat_map(|data| find_all(data, &needle))
            // SAFETY: a match inside a data section, so the byte before it is mapped too.
            .filter(|&found| unsafe { *found.sub(1) } == 0)
            .map(|found| image.rva_of(found))
            .collect();
        if strings.is_empty() {
            return Err(format!("{}: type name not found", self.name));
        }
        let functions = image
            .functions_loading(&strings)
            .map_err(|reason| format!("{}: {reason}", self.name))?;
        let base = image.base as usize;
        let loads_name = |entry: usize| {
            entry
                .checked_sub(base)
                .and_then(|rva| u32::try_from(rva).ok())
                .is_some_and(|rva| functions.contains(&rva))
        };
        let mut tables = Vec::new();
        for data in image.data_sections() {
            let entries = data.len() / 8;
            // SAFETY: sections start page-aligned, so every 8-byte slot is aligned and in bounds.
            let slots =
                unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<usize>(), entries) };
            for (index, &first) in slots.iter().enumerate() {
                let Some(table) = slots.get(index..=index + self.length) else {
                    break;
                };
                if loads_name(first)
                    && loads_name(table[2])
                    && loads_name(table[3])
                    && table[..self.length]
                        .iter()
                        .all(|&entry| is_code(entry as *const u8))
                    && !is_code(table[self.length] as *const u8)
                {
                    tables.push(table.as_ptr().cast::<*const u8>());
                }
            }
        }
        if tables.is_empty() {
            return Err(format!(
                "{}: no table of {} functions found",
                self.name, self.length
            ));
        }
        Ok(tables)
    }
}

impl SigMatch {
    /// The function called by the `call rel32` (E8) instruction `offset` bytes into the match, if it
    /// is one and calls the start of a game function.
    ///
    /// # Safety
    /// `offset + 5` must lie within the matched pattern.
    pub unsafe fn call_target(&self, offset: usize) -> Option<*const u8> {
        // SAFETY: per the contract, the instruction lies in the matched (mapped) code.
        unsafe {
            let call = self.address.add(offset);
            if *call != 0xE8 {
                return None;
            }
            let relative = call.add(1).cast::<i32>().read_unaligned() as isize;
            let target = call.add(5).wrapping_offset(relative);
            is_function_start(target).then_some(target)
        }
    }
}

/// The whole code of a small leaf function, with holes for the values to read from it. Leaf
/// functions (no calls, no stack frame) have no unwind entry, so a [`FunctionSig`] can't find
/// them; a shape is checked against a function found another way instead, e.g. among a class's
/// virtual functions. Keep the `name: "...", shape: "..."` shape: `et.py sigcheck` parses these
/// declarations.
pub struct CodeShape {
    pub name: &'static str,
    pub shape: &'static str,
}

impl CodeShape {
    /// Whether the game code at `address` has this shape.
    pub fn matches(&self, address: *const u8) -> bool {
        let Ok(pattern) = parse_pattern(self.shape) else {
            return false;
        };
        GameImage::get()
            .code_at(address, pattern.len())
            .is_some_and(|code| {
                pattern
                    .iter()
                    .zip(code)
                    .all(|(want, have)| want.is_none_or(|w| w == *have))
            })
    }
}

/// Code looked for inside a function found another way, to read values from it. Keep the `name:
/// "...", function: "...", shape: "...", within: N` shape: `et.py sigcheck` parses these
/// declarations, and looks in the function of the [`FunctionSig`] called `function`.
#[cfg_attr(not(feature = "vehicle-menu"), allow(dead_code))]
pub struct InnerShape {
    pub name: &'static str,
    pub function: &'static str,
    pub shape: &'static str,
    /// How far into the function the code may start.
    pub within: usize,
}

#[cfg_attr(not(feature = "vehicle-menu"), allow(dead_code))]
impl InnerShape {
    /// Where the code is in the function starting at `function`.
    pub fn find(&self, function: *const u8) -> Result<*const u8, String> {
        let code = CodeShape {
            name: self.name,
            shape: self.shape,
        };
        (0..self.within)
            .map(|offset| function.wrapping_add(offset))
            .find(|&address| code.matches(address))
            .ok_or_else(|| format!("{} not found in {}", self.name, self.function))
    }
}

/// The targets of the direct calls (`call rel32`, E8) in `function`'s main part (its unwind table
/// entry), in order, e.g. to find a leaf function through its caller. Every E8 byte counts, also
/// inside other instructions, so check the targets (e.g. with a [`CodeShape`]).
pub fn direct_calls(function: *const u8) -> Vec<*const u8> {
    let image = GameImage::get();
    let Some(rva) = image.rva_in(function) else {
        return Vec::new();
    };
    let Ok(index) = image.functions.binary_search_by_key(&rva, |entry| entry[0]) else {
        return Vec::new();
    };
    image.calls_between(rva, image.functions[index][1])
}

/// Like [`direct_calls`], in every part of `function`: its main part and the parts the compiler
/// split off it (chained unwind entries: the rest of a long function, or code it rarely runs),
/// which can lie anywhere in the exe. Part by part, in the exe's order. E.g. to check that a
/// function calls another, wherever in it the call is.
pub fn direct_calls_in_all_parts(function: *const u8) -> Vec<*const u8> {
    let image = GameImage::get();
    let Some(rva) = image.rva_in(function) else {
        return Vec::new();
    };
    image
        .parts_of(rva)
        .flat_map(|(begin, end)| image.calls_between(begin, end))
        .collect()
}

/// The data that `function` reads 8 bytes of with `mov r64, [rip + disp32]`, in every part of it
/// (as [`direct_calls_in_all_parts`]: a function's first unwind entry can be a few bytes long, e.g.
/// `AddCategoriesAndActions`' stub's, 7), in order: each address whose 8 bytes lie in the game
/// exe's data sections (so they can be read), e.g. a static `FName` an event stub looks its event
/// up by. Like [`direct_calls`], every byte counts, so check what's read.
pub fn rip_loads(function: *const u8) -> Vec<*const u8> {
    let image = GameImage::get();
    let Some(rva) = image.rva_in(function) else {
        return Vec::new();
    };
    image
        .parts_of(rva)
        .flat_map(|(begin, end)| image.rip_loads_between(begin, end))
        .collect()
}

/// Every pointer-sized slot of the game exe's data sections holding `address`: where a function is
/// listed in virtual function tables (a table's other entries lie around it).
pub fn pointers_to(address: *const u8) -> Vec<*const usize> {
    let mut found = Vec::new();
    for data in GameImage::get().data_sections() {
        // SAFETY: sections start page-aligned, so every 8-byte slot is aligned and in bounds.
        let slots =
            unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<usize>(), data.len() / 8) };
        found.extend(
            slots
                .iter()
                .filter(|&&slot| slot == address as usize)
                .map(|slot| slot as *const usize),
        );
    }
    found
}

/// Whether `address` lies in the game exe's code. Unlike [`is_function_start`], this holds for
/// leaf functions too, e.g. to check a pointer read from a vtable before calling it.
pub fn is_code(address: *const u8) -> bool {
    GameImage::get().code_at(address, 1).is_some()
}

/// Whether `address` is where a function of the game exe starts (per its unwind table), e.g. to
/// check a code pointer read from game data before hooking it. Leaf functions aren't listed there:
/// see [`is_code`].
pub fn is_function_start(address: *const u8) -> bool {
    let image = GameImage::get();
    let Some(rva) = (address as usize)
        .checked_sub(image.base as usize)
        .and_then(|rva| u32::try_from(rva).ok())
    else {
        return false;
    };
    image
        .functions
        .binary_search_by_key(&rva, |function| function[0])
        .is_ok()
}

/// Another module of the game (a DLL it loaded, e.g. PhysX's), to check that code pointers read
/// from game data lead into it before calling them.
pub struct Module(GameImage);

impl Module {
    /// The loaded module called `name` (e.g. `"PhysX3Common_x64.dll"`), if it is loaded. Only for
    /// modules the game keeps loaded until it quits.
    pub fn find(name: &str) -> Option<Self> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name; a loaded module's PE headers are mapped while it's loaded,
        // which per the contract is as long as the game runs.
        unsafe {
            let base = GetModuleHandleW(wide.as_ptr());
            (!base.is_null()).then(|| Self(GameImage::parse(base as *const u8)))
        }
    }

    /// Whether `address` lies in the module's code.
    pub fn is_code(&self, address: *const u8) -> bool {
        self.0.code_at(address, 1).is_some()
    }
}

/// A module (the game's main one, or [`Module`]) as mapped in memory.
struct GameImage {
    base: *const u8,
    /// (rva, size) of executable sections.
    code: Vec<(u32, u32)>,
    /// (rva, size) of readable, non-executable sections (constants, strings, ...).
    data: Vec<(u32, u32)>,
    /// (begin, end, unwind info) RVAs from the exception directory, sorted by begin.
    functions: &'static [[u32; 3]],
}

// SAFETY: the image is mapped for the whole process lifetime and only read.
unsafe impl Send for GameImage {}
unsafe impl Sync for GameImage {}

impl GameImage {
    fn get() -> &'static GameImage {
        static IMAGE: OnceLock<GameImage> = OnceLock::new();
        // SAFETY: the main module's PE headers are mapped and valid while the process runs.
        IMAGE.get_or_init(|| unsafe {
            Self::parse(GetModuleHandleW(core::ptr::null()) as *const u8)
        })
    }

    unsafe fn parse(base: *const u8) -> GameImage {
        // SAFETY (whole fn): reads PE header fields at offsets defined by the PE format.
        unsafe {
            let read_u16 = |off: usize| (base.add(off) as *const u16).read_unaligned();
            let read_u32 = |off: usize| (base.add(off) as *const u32).read_unaligned();
            let nt = read_u32(0x3C) as usize;
            let section_count = read_u16(nt + 6) as usize;
            let optional = nt + 24;
            let optional_size = read_u16(nt + 20) as usize;
            let exception_dir = optional + 112 + 3 * 8; // PE32+ data directory #3
            let (pdata_rva, pdata_size) = (read_u32(exception_dir), read_u32(exception_dir + 4));

            const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
            const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;
            // (rva, virtual size, characteristics) of each section.
            let sections: Vec<(u32, u32, u32)> = (0..section_count)
                .map(|i| optional + optional_size + i * 40)
                .map(|s| (read_u32(s + 12), read_u32(s + 8), read_u32(s + 36)))
                .collect();
            let with = |wanted: u32, unwanted: u32| {
                sections
                    .iter()
                    .filter(|&&(_, _, flags)| flags & wanted == wanted && flags & unwanted == 0)
                    .map(|&(rva, size, _)| (rva, size))
                    .collect()
            };
            let functions = std::slice::from_raw_parts(
                base.add(pdata_rva as usize) as *const [u32; 3],
                pdata_size as usize / 12,
            );
            GameImage {
                base,
                code: with(IMAGE_SCN_MEM_EXECUTE, 0),
                data: with(IMAGE_SCN_MEM_READ, IMAGE_SCN_MEM_EXECUTE),
                functions,
            }
        }
    }

    fn code_sections(&self) -> impl Iterator<Item = &'static [u8]> + '_ {
        self.sections(&self.code)
    }

    fn data_sections(&self) -> impl Iterator<Item = &'static [u8]> + '_ {
        self.sections(&self.data)
    }

    fn sections<'a>(
        &'a self,
        sections: &'a [(u32, u32)],
    ) -> impl Iterator<Item = &'static [u8]> + 'a {
        sections.iter().map(|&(rva, size)| {
            // SAFETY: the image's sections are mapped and readable for their virtual size.
            unsafe { std::slice::from_raw_parts(self.base.add(rva as usize), size as usize) }
        })
    }

    /// The `length` bytes of code at `address`, if they all lie in one of the code sections.
    fn code_at(&self, address: *const u8, length: usize) -> Option<&'static [u8]> {
        let rva = (address as usize).checked_sub(self.base as usize)?;
        self.code_sections().find_map(|code| {
            let start = self.rva_of(code.as_ptr()) as usize;
            let offset = rva.checked_sub(start)?;
            code.get(offset..offset.checked_add(length)?)
        })
    }

    /// The `mov r64, [rip + disp32]` loads from the data sections in the code from RVA `begin` to
    /// `end` (see [`rip_loads`]).
    fn rip_loads_between(&self, begin: u32, end: u32) -> Vec<*const u8> {
        let start = self.base.wrapping_add(begin as usize);
        // A load starting in the part may end a few bytes past it.
        let Some(code) = self.code_at(start, (end.saturating_sub(begin) + 6) as usize) else {
            return Vec::new();
        };
        let starts = end.saturating_sub(begin) as usize;
        // REX.W (48 or 4C), 8B, ModRM with mod 00 and r/m 101 (rip-relative), then disp32.
        code.windows(7)
            .take(starts)
            .enumerate()
            .filter(|(_, bytes)| matches!(bytes[0], 0x48 | 0x4C) && bytes[1] == 0x8B)
            .filter(|(_, bytes)| bytes[2] & 0xC7 == 0x05)
            .map(|(at, bytes)| {
                let displacement = i32::from_le_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]);
                start
                    .wrapping_add(at + 7)
                    .wrapping_offset(displacement as isize)
            })
            .filter(|&target| self.is_data(target, 8))
            .collect()
    }

    /// Whether the `length` bytes at `address` all lie in one of the data sections.
    fn is_data(&self, address: *const u8, length: usize) -> bool {
        let Some(rva) = (address as usize).checked_sub(self.base as usize) else {
            return false;
        };
        self.data_sections().any(|data| {
            let start = self.rva_of(data.as_ptr()) as usize;
            rva.checked_sub(start)
                .and_then(|offset| data.get(offset..offset.checked_add(length)?))
                .is_some()
        })
    }

    /// Start RVAs of the functions loading the address of one of `strings` (RVAs), each once.
    fn functions_loading(&self, strings: &[u32]) -> Result<Vec<u32>, String> {
        // `lea r64, [rip + disp32]`: REX.W (48 or 4C), 8D, ModRM with mod 00 and r/m 101.
        let mut functions: Vec<u32> = Vec::new();
        for code in self.code_sections() {
            for at in 0..code.len().saturating_sub(7) {
                if !matches!(code[at], 0x48 | 0x4C)
                    || code[at + 1] != 0x8D
                    || code[at + 2] & 0xC7 != 0x05
                {
                    continue;
                }
                let displacement =
                    i32::from_le_bytes([code[at + 3], code[at + 4], code[at + 5], code[at + 6]]);
                let rva = self.rva_of(code[at..].as_ptr());
                let target = (rva + 7).wrapping_add_signed(displacement);
                if strings.contains(&target) {
                    let function = self
                        .function_containing(rva)
                        .ok_or_else(|| format!("reference at RVA 0x{rva:X} outside functions"))?;
                    if !functions.contains(&function) {
                        functions.push(function);
                    }
                }
            }
        }
        Ok(functions)
    }

    /// The RVA of an address inside the image.
    fn rva_of(&self, address: *const u8) -> u32 {
        (address as usize - self.base as usize) as u32
    }

    /// The RVA of `address`, if it may lie inside the image (it is past its base).
    fn rva_in(&self, address: *const u8) -> Option<u32> {
        (address as usize)
            .checked_sub(self.base as usize)
            .and_then(|rva| u32::try_from(rva).ok())
    }

    /// The targets of the direct calls in the code from RVA `begin` to `end` that lead into code
    /// (see [`direct_calls`]).
    fn calls_between(&self, begin: u32, end: u32) -> Vec<*const u8> {
        let start = self.base.wrapping_add(begin as usize);
        let Some(code) = self.code_at(start, end.saturating_sub(begin) as usize) else {
            return Vec::new();
        };
        code.windows(5)
            .enumerate()
            .filter(|(_, bytes)| bytes[0] == 0xE8)
            .map(|(at, bytes)| {
                let relative = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
                start
                    .wrapping_add(at + 5)
                    .wrapping_offset(relative as isize)
            })
            .filter(|&target| self.code_at(target, 1).is_some())
            .collect()
    }

    /// Start RVA of the function containing `rva`, following chained entries (code the compiler
    /// split off into separate chunks) back to the primary function.
    fn function_containing(&self, rva: u32) -> Option<u32> {
        let index = self
            .functions
            .partition_point(|f| f[0] <= rva)
            .checked_sub(1)?;
        let entry = self.functions[index];
        (rva < entry[1]).then(|| self.primary_start(entry))
    }

    /// The (begin, end) RVAs of each part of the function starting at RVA `start`: its own unwind
    /// table entry and the entries chained back to it, in the exe's order.
    fn parts_of(&self, start: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.functions
            .iter()
            .filter(move |&&entry| self.primary_start(entry) == start)
            .map(|&[begin, end, _]| (begin, end))
    }

    /// Start RVA of the function an unwind table entry belongs to: the entry's own, or for a
    /// chained entry (a part split off a function), the start of the entry it chains back to.
    fn primary_start(&self, [begin, _, mut unwind]: [u32; 3]) -> u32 {
        let mut start = begin;
        for _ in 0..8 {
            // SAFETY: unwind info RVAs come from the exception directory of this image.
            unsafe {
                let info = self.base.add(unwind as usize);
                const UNW_FLAG_CHAININFO: u8 = 0x4;
                if (*info >> 3) & UNW_FLAG_CHAININFO == 0 {
                    return start;
                }
                let code_count = *info.add(2) as usize;
                let parent = info.add(4 + 2 * (code_count + (code_count & 1))) as *const [u32; 3];
                [start, _, unwind] = parent.read_unaligned();
            }
        }
        start
    }
}

fn parse_pattern(pattern: &str) -> Result<Vec<Option<u8>>, String> {
    pattern
        .split_whitespace()
        .map(|token| match token {
            "?" | "??" => Ok(None),
            hex => u8::from_str_radix(hex, 16)
                .map(Some)
                .map_err(|_| format!("bad pattern byte '{hex}'")),
        })
        .collect()
}

/// Every position in `haystack` where `pattern` matches.
fn find_all(haystack: &[u8], pattern: &[Option<u8>]) -> Vec<*const u8> {
    // A fast substring search for the pattern's longest run of fixed bytes finds the few places
    // worth checking whole. Searching from each hit's next byte finds overlapping hits too.
    let (anchor, run) = longest_fixed_run(pattern);
    let finder = memmem::Finder::new(&run);
    let mut found = Vec::new();
    let mut from = anchor;
    while let Some(hit) = haystack.get(from..).and_then(|rest| finder.find(rest)) {
        let start = from + hit - anchor;
        let candidate = haystack.get(start..start + pattern.len());
        if candidate.is_some_and(|candidate| {
            pattern
                .iter()
                .zip(candidate)
                .all(|(want, have)| want.is_none_or(|w| w == *have))
        }) {
            found.push(haystack[start..].as_ptr());
        }
        from += hit + 1;
    }
    found
}

/// Where the longest run of fixed (non-wildcard) bytes in `pattern` starts, and its bytes.
fn longest_fixed_run(pattern: &[Option<u8>]) -> (usize, Vec<u8>) {
    let mut best = (0, Vec::new());
    let mut start = 0;
    for run in pattern.split(Option::is_none) {
        if run.len() > best.1.len() {
            best = (start, run.iter().flatten().copied().collect());
        }
        start += run.len() + 1;
    }
    best
}
