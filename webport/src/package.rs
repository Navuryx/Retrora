//! Cooked UE 4.16 packages (`.umap`/`.uasset` + `.uexp` + `.ubulk`), as far as the island needs: the name, import and export
//! tables and an export's tagged properties. A port of `tools/uasset.py`.

use std::collections::HashMap;

const TAG: u32 = 0x9E2A_83C1;

pub struct Reader<'a> {
    pub d: &'a [u8],
    pub p: usize,
}

impl<'a> Reader<'a> {
    pub fn new(d: &'a [u8], p: usize) -> Self {
        Self { d, p }
    }
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.d.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    pub fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    pub fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    pub fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    pub fn guid(&mut self) -> Option<&'a [u8]> {
        self.take(16)
    }
    pub fn fstring(&mut self) -> Option<String> {
        let n = self.i32()?;
        if n == 0 {
            return Some(String::new());
        }
        if n < 0 {
            let raw = self.take((-n) as usize * 2)?;
            let units: Vec<u16> = raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            return Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string());
        }
        let raw = self.take(n as usize)?;
        Some(raw.iter().map(|&c| c as char).collect::<String>().trim_end_matches('\0').to_string())
    }
}

pub struct Export {
    pub class_index: i32,
    pub super_index: i32,
    pub outer: i32,
    pub name: String,
    pub size: i64,
    pub offset: i64,
}

pub struct Import {
    pub class_name: String,
    pub outer: i32,
    pub name: String,
}

#[derive(Clone, Debug)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Float(f32),
    Ref(i32),
    Name(String),
    Str(String),
    Vec3(f32, f32, f32),
    Vec4(f32, f32, f32, f32),
    IntPoint(i32, i32),
    Refs(Vec<i32>),
    Strs(Vec<String>),
    /// An array of structs serialized with tags: each element's properties.
    Structs(Vec<Props>),
    /// A struct serialized with tags.
    Struct(Props),
    Other,
}

impl Value {
    pub fn int(&self) -> Option<i32> {
        match self {
            Value::Int(v) => Some(*v),
            _ => None,
        }
    }
    pub fn reference(&self) -> Option<i32> {
        match self {
            Value::Ref(v) => Some(*v),
            _ => None,
        }
    }
}

pub type Props = HashMap<String, Value>;

pub struct Package {
    pub header: Vec<u8>,
    pub uexp: Vec<u8>,
    pub ubulk: Vec<u8>,
    pub ver: i32,
    pub total_header: i64,
    pub names: Vec<String>,
    pub imports: Vec<Import>,
    pub exports: Vec<Export>,
}

impl Package {
    pub fn parse(header: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) -> Option<Package> {
        let mut r = Reader::new(&header, 0);
        if r.u32()? != TAG {
            return None;
        }
        let legacy = r.i32()?;
        if legacy != -4 {
            r.i32()?;
        }
        let mut ver = r.i32()?;
        r.i32()?; // licensee
        if ver == 0 {
            ver = 510; // cooked "unversioned": what 4.16 writes
        }
        if legacy <= -2 {
            let count = r.i32()?;
            for _ in 0..count.max(0) {
                if legacy < -5 {
                    r.guid()?;
                    r.i32()?;
                } else {
                    r.guid()?;
                    r.i32()?;
                    r.fstring()?;
                }
            }
        }
        let total_header = r.i32()? as i64;
        r.fstring()?;
        r.u32()?;
        let (name_count, name_offset) = (r.i32()?, r.i32()?);
        if ver >= 459 {
            r.i32()?;
            r.i32()?;
        }
        let (export_count, export_offset) = (r.i32()?, r.i32()?);
        let (import_count, import_offset) = (r.i32()?, r.i32()?);
        let depends_offset = r.i32()?;
        let mut pkg = Package { header: Vec::new(), uexp, ubulk, ver, total_header, names: Vec::new(), imports: Vec::new(), exports: Vec::new() };
        let mut r = Reader::new(&header, name_offset as usize);
        for _ in 0..name_count.max(0) {
            pkg.names.push(r.fstring()?);
            if ver >= 504 {
                r.u16()?;
                r.u16()?;
            }
        }
        let mut r = Reader::new(&header, import_offset as usize);
        for _ in 0..import_count.max(0) {
            pkg.fname(&mut r)?;
            let class_name = pkg.fname(&mut r)?;
            let outer = r.i32()?;
            let name = pkg.fname(&mut r)?;
            pkg.imports.push(Import { class_name, outer, name });
        }
        let span_end = if depends_offset > export_offset { depends_offset as usize } else { header.len() };
        let entry = (span_end.saturating_sub(export_offset as usize)) / (export_count.max(1) as usize);
        let mut r = Reader::new(&header, export_offset as usize);
        for _ in 0..export_count.max(0) {
            let start = r.p;
            let class_index = r.i32()?;
            let super_index = r.i32()?;
            if entry == 96 || entry == 104 {
                r.i32()?; // template
            }
            let outer = r.i32()?;
            let name = pkg.fname(&mut r)?;
            r.u32()?; // flags
            let (size, offset) = if entry == 100 || entry == 104 { (r.i64()?, r.i64()?) } else { (r.i32()? as i64, r.i32()? as i64) };
            pkg.exports.push(Export { class_index, super_index, outer, name, size, offset });
            r.p = start + entry;
        }
        pkg.header = header;
        Some(pkg)
    }

    pub fn fname(&self, r: &mut Reader) -> Option<String> {
        let (index, number) = (r.i32()?, r.i32()?);
        if number < 0 {
            return None;
        }
        let base = usize::try_from(index).ok().and_then(|i| self.names.get(i)).cloned().unwrap_or_else(|| format!("<name {index}>"));
        Some(if number == 0 { base } else { format!("{base}_{}", number - 1) })
    }

    pub fn ref_name(&self, index: i32) -> Option<&str> {
        if index > 0 {
            self.exports.get(index as usize - 1).map(|e| e.name.as_str())
        } else if index < 0 {
            self.imports.get((-index) as usize - 1).map(|i| i.name.as_str())
        } else {
            None
        }
    }

    /// An import's full path: its package, then each outer down to it (`/Game/A/B.B`, `/Game/A/B.B:Sub`).
    pub fn import_path(&self, index: i32) -> String {
        let mut parts = Vec::new();
        let mut i = index;
        for _ in 0..16 {
            if i >= 0 {
                break;
            }
            let Some(im) = self.imports.get((-i) as usize - 1) else { break };
            parts.push(im.name.clone());
            i = im.outer;
        }
        parts.reverse();
        match parts.len() {
            0 => String::new(),
            1 => parts[0].clone(),
            _ => format!("{}.{}", parts[0], parts[1..].join(":")),
        }
    }

    pub fn class_name(&self, e: &Export) -> &str {
        self.ref_name(e.class_index).unwrap_or("Class")
    }

    pub fn export_bytes(&self, e: &Export) -> &[u8] {
        let start = (e.offset - self.total_header).max(0) as usize;
        let end = (start + e.size.max(0) as usize).min(self.uexp.len());
        self.uexp.get(start..end).unwrap_or(&[])
    }

    /// The tagged properties at the start of an export, and where they end.
    pub fn properties(&self, data: &[u8]) -> Option<(Props, usize)> {
        let mut r = Reader::new(data, 0);
        let props = self.tagged(&mut r)?;
        Some((props, r.p))
    }

    fn tagged(&self, r: &mut Reader) -> Option<Props> {
        let mut props = Props::new();
        loop {
            let name = self.fname(r)?;
            if name == "None" {
                return Some(props);
            }
            let ptype = self.fname(r)?;
            let size = r.i32()? as usize;
            let array_index = r.i32()?;
            let (mut struct_name, mut inner, mut bool_value) = (String::new(), String::new(), false);
            match ptype.as_str() {
                "StructProperty" => {
                    struct_name = self.fname(r)?;
                    if self.ver >= 441 {
                        r.guid()?;
                    }
                }
                "BoolProperty" => bool_value = r.u8()? != 0,
                "ByteProperty" | "EnumProperty" | "ArrayProperty" | "SetProperty" => inner = self.fname(r)?,
                "MapProperty" => {
                    self.fname(r)?;
                    self.fname(r)?;
                }
                _ => {}
            }
            if self.ver >= 503 && r.u8()? != 0 {
                r.guid()?;
            }
            let start = r.p;
            let value = self.value(r, &ptype, size, &struct_name, &inner, bool_value).unwrap_or(Value::Other);
            r.p = start + size;
            let key = if array_index == 0 { name } else { format!("{name}[{array_index}]") };
            props.insert(key, value);
        }
    }

    fn value(&self, r: &mut Reader, ptype: &str, size: usize, struct_name: &str, inner: &str, bool_value: bool) -> Option<Value> {
        Some(match ptype {
            "BoolProperty" => Value::Bool(bool_value),
            "IntProperty" => Value::Int(r.i32()?),
            "FloatProperty" => Value::Float(r.f32()?),
            "ObjectProperty" => Value::Ref(r.i32()?),
            "NameProperty" => Value::Name(self.fname(r)?),
            "StrProperty" => Value::Str(r.fstring()?),
            // FText: flags, history type, then for a plain text its namespace, key and source string (what the
            // English client shows); a culture-invariant text has a flag and the string.
            "TextProperty" => {
                r.u32()?;
                match r.u8()? as i8 {
                    0 => {
                        r.fstring()?;
                        r.fstring()?;
                        Value::Str(r.fstring()?)
                    }
                    -1 if r.i32()? != 0 => Value::Str(r.fstring()?),
                    _ => Value::Other,
                }
            }
            "ByteProperty" if size == 8 => Value::Name(self.fname(r)?),
            "ByteProperty" => Value::Int(r.u8()? as i32),
            "StructProperty" => match struct_name {
                "Vector" | "Rotator" => Value::Vec3(r.f32()?, r.f32()?, r.f32()?),
                "Vector4" | "Quat" | "LinearColor" => Value::Vec4(r.f32()?, r.f32()?, r.f32()?, r.f32()?),
                "IntPoint" => Value::IntPoint(r.i32()?, r.i32()?),
                "Guid" | "Color" | "Vector2D" | "Box" | "Box2D" | "IntVector" | "Plane" | "Matrix" | "SoftObjectPath" | "SoftClassPath" | "GameplayTagContainer" => Value::Other,
                _ => Value::Struct(self.tagged(r)?),
            },
            "ArrayProperty" if inner == "StructProperty" => {
                let n = r.i32()?.max(0) as usize;
                // the elements' own tag: name, type, size, index, struct name, struct guid, property guid flag
                self.fname(r)?;
                self.fname(r)?;
                r.i32()?;
                r.i32()?;
                let element = self.fname(r)?;
                if self.ver >= 441 {
                    r.guid()?;
                }
                if self.ver >= 503 && r.u8()? != 0 {
                    r.guid()?;
                }
                if matches!(element.as_str(), "Vector" | "Rotator" | "Vector4" | "Quat" | "LinearColor" | "Guid" | "Color" | "Vector2D" | "IntPoint" | "Box") {
                    Value::Other
                } else {
                    Value::Structs((0..n).map(|_| self.tagged(r)).collect::<Option<Vec<_>>>()?)
                }
            }
            "ArrayProperty" if matches!(inner, "AssetObjectProperty" | "SoftObjectProperty" | "StrProperty") => {
                let n = r.i32()?.max(0) as usize;
                Value::Strs((0..n).map(|_| r.fstring()).collect::<Option<Vec<_>>>()?)
            }
            "AssetObjectProperty" | "SoftObjectProperty" => Value::Str(r.fstring()?),
            "ArrayProperty" if inner == "ObjectProperty" => {
                let n = r.i32()?.max(0) as usize;
                Value::Refs((0..n).map(|_| r.i32()).collect::<Option<Vec<_>>>()?)
            }
            _ => Value::Other,
        })
    }
}
