//! Source line table read from the `.debug_line` section of an ELF built with `basil -g` or `xc8-cc -g`:
//! program-memory address (bytes on a PIC18, words on a PIC16) -> (source file, line). The simulator uses it to show the BASIC or C line that is executing.

use gimli::{AttributeValue, EndianSlice, LittleEndian};
use object::{Object, ObjectSection};
use std::path::PathBuf;

#[derive(Debug, Default, Clone)]
pub struct LineMap {
    /// Source files (absolute when the compiler recorded them so).
    pub files: Vec<PathBuf>,
    /// (address, file index, line), sorted by address; each row holds until the next one.
    rows: Vec<(u32, u32, u32)>,
    /// End of the last sequence: addresses at or past it have no line.
    ends: Vec<u32>,
}

impl LineMap {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Parses the line programs of an ELF image. Errors are returned as text for the status line.
    pub fn from_elf(bytes: &[u8]) -> Result<Self, String> {
        let obj = object::File::parse(bytes).map_err(|e| e.to_string())?;
        let data = debug_section(bytes, &obj, ".debug_line").ok_or("no .debug_line (build with basil -g or xc8-cc -g)")?;
        let data = &data[..];
        let dl = gimli::DebugLine::new(data, LittleEndian);
        let dirs = comp_dirs(bytes, &obj);
        let mut map = LineMap::default();
        let mut off = 0usize;
        while off + 4 <= data.len() {
            // Each compilation unit has its own program: step by its initial length field.
            let len = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]) as usize;
            let next = off + 4 + len;
            let prog = dl.program(gimli::DebugLineOffset(off), address_size(&dl, off), None, None).map_err(|e| e.to_string())?;
            let mut rows = prog.rows();
            let mut local: Vec<PathBuf> = Vec::new();
            while let Some((hdr, row)) = rows.next_row().map_err(|e| e.to_string())? {
                if local.is_empty() {
                    local = file_list(hdr);
                    if let Some(d) = dirs.get(&off) {
                        make_absolute(&mut local, d);
                    }
                }
                let line = row.line().map_or(0, |l| l.get() as u32);
                let addr = row.address() as u32;
                if row.end_sequence() {
                    map.ends.push(addr);
                } else if line != 0 {
                    // A file is listed only when it has code: compilers name every file they know in the header.
                    let path = local.get(row.file_index() as usize).cloned().unwrap_or_default();
                    let fi = match map.files.iter().position(|f| *f == path) {
                        Some(i) => i,
                        None => {
                            map.files.push(path);
                            map.files.len() - 1
                        }
                    } as u32;
                    map.rows.push((addr, fi, line));
                }
            }
            off = next;
        }
        Ok(map.sorted())
    }

    /// A line table from rows `(address, index into files, line)` that a compiler wrote some other way (the
    /// COFF file of a PIC BASIC compiler). `ends` are program addresses where code stops. Rows for line 0 (generated code) are left out.
    pub fn from_rows(files: Vec<PathBuf>, rows: Vec<(u32, u32, u32)>, ends: Vec<u32>) -> Self {
        LineMap { files, rows: rows.into_iter().filter(|r| r.2 != 0).collect(), ends }.sorted()
    }

    fn sorted(mut self) -> Self {
        self.rows.sort_by_key(|r| r.0); // stable: rows at one address stay in program order
        // Several rows at one address (XC8 writes `{` and the first statement there) have no code between them: the last one is the
        // line a debugger shows, so keep it.
        let mut kept: Vec<(u32, u32, u32)> = Vec::new();
        for r in self.rows.drain(..) {
            match kept.last_mut() {
                Some(k) if k.0 == r.0 => *k = r,
                _ => kept.push(r),
            }
        }
        self.rows = kept;
        self
    }

    /// The BASIC source position of the instruction at `addr`; None for generated code.
    pub fn lookup(&self, addr: u32) -> Option<(&PathBuf, u32)> {
        let i = self.rows.partition_point(|r| r.0 <= addr).checked_sub(1)?;
        let (a, f, l) = self.rows[i];
        // A row ends at the next row's address; the instruction at `addr` belongs to it when no sequence ended between.
        if self.ends.iter().any(|e| *e > a && *e <= addr) {
            return None;
        }
        let file = &self.files[f as usize];
        // Generated assembly (main.S, XC8's t.s and startup.s, .inc files) is not source the user wrote.
        is_source(file).then_some((file, l))
    }

    /// The lowest address generated for `line` of `file`: where a breakpoint on that source line goes.
    pub fn first_addr(&self, file: &std::path::Path, line: u32) -> Option<u32> {
        let fi = self.files.iter().position(|f| f == file)? as u32;
        self.rows.iter().filter(|r| r.1 == fi && r.2 == line).map(|r| r.0).min()
    }

    /// Source files that contain code (BASIC and C), sorted by path.
    pub fn source_files(&self) -> Vec<&PathBuf> {
        let mut v: Vec<&PathBuf> = self.files.iter().filter(|f| is_source(f)).collect();
        v.sort();
        v
    }
}

/// A file a person wrote and can step through: BASIC (`.bas`) or C (`.c`, and `.h` for code in headers). The assembly the
/// compilers generate (`.s`, `.S`, `.asm`) and the include files are not.
fn is_source(file: &std::path::Path) -> bool {
    file.extension().is_some_and(|e| ["bas", "c", "h"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Names relative to the compilation directory `dir` (XC-DSC writes `prog.c`) are made absolute with it, so that each is
/// the same path a debugger client or the window gives for the file. Only where the file is there: an ELF built
/// elsewhere keeps its relative names.
fn make_absolute(files: &mut [PathBuf], dir: &std::path::Path) {
    for f in files.iter_mut().filter(|f| !f.as_os_str().is_empty() && f.is_relative()) {
        if dir.join(&*f).is_file() {
            *f = dir.join(&*f);
        }
    }
}

/// The compilation directory (`DW_AT_comp_dir`) of each unit, by the offset of its line program (`DW_AT_stmt_list`).
fn comp_dirs(bytes: &[u8], obj: &object::File<'_>) -> std::collections::HashMap<usize, PathBuf> {
    let mut out = std::collections::HashMap::new();
    // `.debug_line` too: making a unit reads its line program header
    let names = [".debug_info", ".debug_abbrev", ".debug_str", ".debug_line"];
    let secs: Vec<std::borrow::Cow<'_, [u8]>> = names.iter().map(|n| debug_section(bytes, obj, n).unwrap_or_default()).collect();
    let load = |id: gimli::SectionId| -> Result<EndianSlice<'_, LittleEndian>, gimli::Error> {
        let i = names.iter().position(|n| *n == id.name());
        Ok(EndianSlice::new(i.map_or(&[][..], |i| &secs[i][..]), LittleEndian))
    };
    let Ok(dwarf) = gimli::Dwarf::load(load) else { return out };
    let mut units = dwarf.units();
    while let Ok(Some(h)) = units.next() {
        let Ok(unit) = dwarf.unit(h) else { continue };
        let mut entries = unit.entries();
        let Ok(Some(root)) = entries.next_dfs() else { continue };
        let dir = root.attr_value(gimli::DW_AT_comp_dir).and_then(|v| dwarf.attr_string(&unit, v).ok());
        if let (Some(AttributeValue::DebugLineRef(o)), Some(d)) = (root.attr_value(gimli::DW_AT_stmt_list), dir) {
            let d = PathBuf::from(d.to_string_lossy().into_owned());
            if d.is_absolute() {
                out.insert(o.0, d);
            }
        }
    }
    out
}

/// The machine number of a dsPIC30F/33 or PIC24 ELF (`EM_DSPIC30F`), as the XC-DSC linker writes it.
pub(crate) const EM_DSPIC: u16 = 118;

/// The machine number of an ELF image (`e_machine`), 0 when the image is too short.
pub(crate) fn elf_machine(bytes: &[u8]) -> u16 {
    bytes.get(18..20).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

/// The contents of debug section `name`. XC-DSC stores every byte of its DWARF sections followed by a zero byte (the
/// sections are laid out in 16-bit units); its own `readelf` drops the padding, and so does this: on a dsPIC ELF whose
/// section has a zero in every odd byte, only the even bytes are kept.
pub(crate) fn debug_section<'a>(bytes: &[u8], obj: &object::File<'a>, name: &str) -> Option<std::borrow::Cow<'a, [u8]>> {
    let data = obj.section_by_name(name)?.data().ok()?;
    if elf_machine(bytes) == EM_DSPIC && data.len() % 2 == 0 && data.iter().skip(1).step_by(2).all(|b| *b == 0) {
        return Some(std::borrow::Cow::Owned(data.iter().step_by(2).copied().collect()));
    }
    Some(std::borrow::Cow::Borrowed(data))
}

/// The size of an address in the line program at `off`. A version 2-4 header does not say, so it is read from the first
/// `DW_LNE_set_address` (`00 len 02 addr...`): the PIC18 tools write 4 bytes, the PIC16 assembler 2.
fn address_size(dl: &gimli::DebugLine<EndianSlice<'_, LittleEndian>>, off: usize) -> u8 {
    let Ok(p) = dl.program(gimli::DebugLineOffset(off), 4, None, None) else { return 4 };
    match p.header().raw_program_buf().slice() {
        [0, len, 2, ..] if (2..=9).contains(len) => len - 1,
        _ => 4,
    }
}

fn file_list(hdr: &gimli::LineProgramHeader<EndianSlice<'_, LittleEndian>>) -> Vec<PathBuf> {
    let text = |v: AttributeValue<EndianSlice<'_, LittleEndian>>| match v {
        AttributeValue::String(s) => Some(String::from_utf8_lossy(s.slice()).into_owned()),
        _ => None,
    };
    let mut out = Vec::new();
    // DWARF 5 numbers files from 0, earlier versions from 1; index 0 is then unused.
    if hdr.version() < 5 {
        out.push(PathBuf::new());
    }
    for f in hdr.file_names() {
        let name = text(f.path_name()).unwrap_or_default();
        let dir = f.directory(hdr).and_then(text).unwrap_or_default();
        let p = PathBuf::from(&name);
        out.push(if p.is_absolute() || dir.is_empty() { p } else { PathBuf::from(dir).join(p) });
    }
    out
}

/// The `.hex` to load for a program given as a `.hex`, a `.elf` or a `.cof` (the hex written with it: beside it, or in `dist/`).
pub fn program_hex(path: &std::path::Path) -> Result<PathBuf, String> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("elf") || e.eq_ignore_ascii_case("cof")) {
        return Ok(path.to_path_buf());
    }
    let stem = path.file_stem().unwrap_or_default();
    [path.with_extension("hex"), path.parent().map(|d| d.join("dist").join(stem).with_extension("hex")).unwrap_or_default()]
        .into_iter()
        .find(|h| h.is_file())
        .ok_or_else(|| format!("no .hex beside {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_name_is_made_absolute_only_where_the_file_is() {
        let dir = std::env::temp_dir().join(format!("picsim-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("here.c"), "").unwrap();
        let mut files = [PathBuf::new(), PathBuf::from("here.c"), PathBuf::from("gone.c")];
        make_absolute(&mut files, &dir);
        let want = [PathBuf::new(), dir.join("here.c"), PathBuf::from("gone.c")];
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(files, want);
    }

    /// XC-DSC's padded DWARF gives the directory the fixture was built in (a Unix path: not absolute on Windows).
    #[cfg(unix)]
    #[test]
    fn the_compilation_directory_of_an_xc_dsc_elf_is_read() {
        let bytes = include_bytes!("../tests/data/xcdsc_frames.elf");
        let dirs = comp_dirs(bytes, &object::File::parse(&bytes[..]).unwrap());
        assert!(!dirs.is_empty() && dirs.values().all(|d| d.ends_with("tests/data")), "{dirs:?}");
    }
}
