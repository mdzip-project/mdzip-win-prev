//! The COM side: `IPersistStream` takes the file, `IFilter` gives its text.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOTIMPL, E_POINTER, E_UNEXPECTED, FILTER_E_TOO_BIG, S_OK,
};
use windows::Win32::Storage::IndexServer::{
    CHUNK_EOC, CHUNK_TEXT, FILTER_E_END_OF_CHUNKS, FILTER_E_NO_MORE_TEXT, FILTER_E_NO_TEXT, FILTER_E_NO_VALUES,
    FILTER_E_UNKNOWNFORMAT, FILTERREGION, FULLPROPSPEC, IFilter, IFilter_Impl, STAT_CHUNK,
};
use windows::Win32::System::Com::StructuredStorage::{PROPSPEC, PROPSPEC_0, PROPVARIANT, PRSPEC_PROPID};
use windows::Win32::System::Com::{
    IClassFactory, IClassFactory_Impl, IPersist_Impl, IPersistStream, IPersistStream_Impl, IStream,
};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PWSTR, Ref, implement};

use crate::archive_stream::read_stream;
use crate::text::{MAX_MDZ_BYTES, Parts, Source};

/// Do not change it: installers and existing machines depend on it.
pub const FILTER_CLSID: GUID = GUID::from_u128(0x7C0F2E5B_4D36_4B0A_9E57_2A6D81C3F94E);

/// The property set and the property that mean "the file's contents".
const PSGUID_STORAGE: GUID = GUID::from_u128(0xB725F130_47EF_101A_A5F1_02608C9EEBAC);
const PID_STG_CONTENTS: u32 = 19;

#[derive(Default)]
struct State {
    source: Option<Source>,
    /// Whether `Init` has been called, and asked for the contents.
    wanted: Option<bool>,
    parts: Parts,
    chunk: u32,
    /// The current chunk's text and how much of it has been given.
    text: Option<String>,
    given: usize,
}

#[implement(IFilter, IPersistStream)]
#[derive(Default)]
pub struct Filter {
    // Windows may call from any thread ("Both").
    state: Mutex<State>,
}

impl Filter {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl IPersist_Impl for Filter_Impl {
    fn GetClassID(&self) -> windows::core::Result<GUID> {
        Ok(FILTER_CLSID)
    }
}

impl IPersistStream_Impl for Filter_Impl {
    fn IsDirty(&self) -> HRESULT {
        E_NOTIMPL
    }

    fn Load(&self, pstm: Ref<IStream>) -> windows::core::Result<()> {
        let mut state = self.state();
        *state = State::default();
        let (bytes, _) = read_stream(pstm.ok()?, MAX_MDZ_BYTES).map_err(|_| FILTER_E_TOO_BIG)?;
        state.source = Some(Source::open(bytes).map_err(|_| FILTER_E_UNKNOWNFORMAT)?);
        Ok(())
    }

    fn Save(&self, _pstm: Ref<IStream>, _fcleardirty: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSizeMax(&self) -> windows::core::Result<u64> {
        Err(E_NOTIMPL.into())
    }
}

impl IFilter_Impl for Filter_Impl {
    fn Init(&self, _grfflags: u32, cattributes: u32, aattributes: *const FULLPROPSPEC, pflags: *mut u32) -> i32 {
        if cattributes > 0 && aattributes.is_null() {
            return E_INVALIDARG.0;
        }
        let mut state = self.state();
        let Some(source) = &state.source else { return E_UNEXPECTED.0 };
        let parts = source.parts();
        // With no list, the contents are what's wanted.
        let wanted = cattributes == 0
            || unsafe { std::slice::from_raw_parts(aattributes, cattributes as usize) }.iter().any(is_contents);
        *state = State { source: state.source.take(), wanted: Some(wanted), parts, ..State::default() };
        if !pflags.is_null() {
            unsafe { *pflags = 0 };
        }
        S_OK.0
    }

    fn GetChunk(&self, pstat: *mut STAT_CHUNK) -> i32 {
        if pstat.is_null() {
            return E_POINTER.0;
        }
        let mut state = self.state();
        let state = &mut *state;
        state.text = None;
        state.given = 0;
        let (Some(source), Some(wanted)) = (&state.source, state.wanted) else { return E_UNEXPECTED.0 };
        let Some(text) = wanted.then(|| state.parts.next(source)).flatten() else { return FILTER_E_END_OF_CHUNKS.0 };
        state.text = Some(text);
        state.chunk += 1;
        let chunk = STAT_CHUNK {
            idChunk: state.chunk,
            // Another document: a phrase doesn't run on from the last one.
            breakType: CHUNK_EOC,
            flags: CHUNK_TEXT,
            // Windows works out the language.
            locale: 0,
            attribute: contents(),
            idChunkSource: state.chunk,
            cwcStartSource: 0,
            cwcLenSource: 0,
        };
        unsafe { pstat.write(chunk) };
        S_OK.0
    }

    fn GetText(&self, pcwcbuffer: *mut u32, awcbuffer: PWSTR) -> i32 {
        if pcwcbuffer.is_null() || awcbuffer.is_null() {
            return E_POINTER.0;
        }
        let room = unsafe { *pcwcbuffer } as usize;
        unsafe { *pcwcbuffer = 0 };
        let mut state = self.state();
        let state = &mut *state;
        let Some(text) = &state.text else { return FILTER_E_NO_TEXT.0 };
        let rest = &text[state.given..];
        if rest.is_empty() {
            return FILTER_E_NO_MORE_TEXT.0;
        }
        // The last place is kept for a null, which the count leaves out. A
        // letter that takes two places stays whole.
        if room < 3 {
            return E_INVALIDARG.0;
        }
        let buffer = unsafe { std::slice::from_raw_parts_mut(awcbuffer.0, room) };
        let mut filled = 0;
        for c in rest.chars() {
            if filled + c.len_utf16() >= room {
                break;
            }
            filled += c.encode_utf16(&mut buffer[filled..]).len();
            state.given += c.len_utf8();
        }
        buffer[filled] = 0;
        unsafe { *pcwcbuffer = filled as u32 };
        S_OK.0
    }

    fn GetValue(&self, _pppropvalue: *mut *mut PROPVARIANT) -> i32 {
        FILTER_E_NO_VALUES.0
    }

    fn BindRegion(&self, _origpos: &FILTERREGION, _riid: *const GUID, _ppunk: *mut *mut c_void) -> i32 {
        E_NOTIMPL.0
    }
}

fn contents() -> FULLPROPSPEC {
    FULLPROPSPEC {
        guidPropSet: PSGUID_STORAGE,
        psProperty: PROPSPEC { ulKind: PRSPEC_PROPID, Anonymous: PROPSPEC_0 { propid: PID_STG_CONTENTS } },
    }
}

fn is_contents(property: &FULLPROPSPEC) -> bool {
    property.guidPropSet == PSGUID_STORAGE
        && property.psProperty.ulKind == PRSPEC_PROPID
        && unsafe { property.psProperty.Anonymous.propid } == PID_STG_CONTENTS
}

#[implement(IClassFactory)]
pub struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, punkouter: Ref<IUnknown>, riid: *const GUID, ppvobject: *mut *mut c_void) -> windows::core::Result<()> {
        if ppvobject.is_null() || riid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if !punkouter.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let filter: IUnknown = Filter::default().into();
        unsafe { filter.query(riid, ppvobject) }.ok()
    }

    fn LockServer(&self, _flock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_zip::build;
    use windows::Win32::UI::Shell::SHCreateMemStream;

    fn loaded(zip: &[u8]) -> windows::core::Result<IFilter> {
        let persist: IPersistStream = Filter::default().into();
        unsafe { persist.Load(&SHCreateMemStream(Some(zip)).unwrap())? };
        persist.cast()
    }

    /// Every chunk's text, read with a buffer of `room`.
    fn read(filter: &IFilter, room: u32) -> Vec<String> {
        let mut chunks = Vec::new();
        let mut stat = STAT_CHUNK::default();
        while unsafe { filter.GetChunk(&mut stat) } == S_OK.0 {
            assert_eq!((stat.idChunk, stat.idChunkSource), (chunks.len() as u32 + 1, chunks.len() as u32 + 1));
            let mut text = Vec::new();
            let mut buffer = vec![0xFFFFu16; room as usize];
            loop {
                let mut count = room;
                match unsafe { filter.GetText(&mut count, PWSTR(buffer.as_mut_ptr())) } {
                    0 => {
                        assert!(count > 0 && buffer[count as usize] == 0);
                        text.extend_from_slice(&buffer[..count as usize]);
                    }
                    end => {
                        assert_eq!(end, FILTER_E_NO_MORE_TEXT.0);
                        break;
                    }
                }
            }
            assert_eq!(unsafe { filter.GetText(&mut { room }, PWSTR(buffer.as_mut_ptr())) }, FILTER_E_NO_MORE_TEXT.0);
            chunks.push(String::from_utf16(&text).unwrap());
        }
        assert_eq!(unsafe { filter.GetChunk(&mut stat) }, FILTER_E_END_OF_CHUNKS.0);
        chunks
    }

    fn init(filter: &IFilter, properties: &[FULLPROPSPEC]) -> i32 {
        unsafe { filter.Init(0, properties, &mut 0) }
    }

    #[test]
    fn text_comes_whole_at_any_buffer_size_and_again_after_init() {
        let filter = loaded(&build(&[("a.md", "One 😀😀 灯台".as_bytes()), ("b.md", b"Two")], None)).unwrap();
        for room in [3, 4, 5, 4096] {
            assert_eq!(init(&filter, &[]), 0);
            assert_eq!(read(&filter, room), ["One 😀😀 灯台", "Two"]);
        }
    }

    #[test]
    fn only_the_contents_are_offered() {
        let filter = loaded(&build(&[("a.md", b"One")], None)).unwrap();
        let mut title = contents();
        title.psProperty.Anonymous.propid = 2;
        assert_eq!(init(&filter, &[title]), 0);
        assert!(read(&filter, 100).is_empty());
        assert_eq!(init(&filter, &[title, contents()]), 0);
        assert_eq!(read(&filter, 100), ["One"]);
    }

    #[test]
    fn a_file_it_cant_read_is_an_error() {
        assert_eq!(loaded(b"not a zip").unwrap_err().code(), FILTER_E_UNKNOWNFORMAT);
        let empty: IFilter = Filter::default().into();
        assert_eq!(init(&empty, &[]), E_UNEXPECTED.0);
        assert_eq!(unsafe { empty.GetChunk(&mut STAT_CHUNK::default()) }, E_UNEXPECTED.0);
    }
}
