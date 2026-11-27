//! Heap places the ported fixes read: where a program's constant table
//! starts in its code (#2143), whether a pixel program tests depth before it
//! runs (#907), the table place of a descriptor ([`Lower::table_place`],
//! #927), and which bound a view heap index clamps to on 1M-capped hosts
//! (the bindless clamp split from the heap's end).

use super::{Lower, RootType, SigElement, Source, StageIo};

/// Whether a pixel program runs its depth and stencil tests before the
/// shader on the console (`DB_SHADER_CONTROL.DEPTH_BEFORE_SHADER`, bit 12:
/// HLSL `[earlydepthstencil]`), so the host is told too (ShaderFlags
/// ForceEarlyDepthStencil; fxceless PR #907). Fixes glass prepass
/// (`PS_AlphaPrepass`) overwriting character depth & velocity behind windows.
pub(super) fn early_depth(io: &StageIo, outputs: &[SigElement]) -> bool {
    const DEPTH_BEFORE_SHADER: u32 = 1 << 12;
    const EXPORTS: u32 = 0b111 | 1 << 8;
    let StageIo::Ps { db_shader_control, .. } = io else {
        return false;
    };
    db_shader_control & DEPTH_BEFORE_SHADER != 0
        && db_shader_control & EXPORTS == 0
        && !outputs.iter().any(|o| matches!(o.kind, 14 | 17 | 18 | 19 | 20))
}

/// Where a program's constant table starts in its code: where its
/// instructions end, unless a load at a fixed offset reads below that (then
/// at `lowest`, the lowest offset any load or descriptor names). The
/// program's constants follow its instructions, and a load at a computed
/// offset reads them, not instruction bytes.
pub(super) fn code_table_start(p: &crate::ir::Program, addresses: &[&crate::resource::Address], lowest: u32) -> u32 {
    let code_end = p
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .map(|i| i.machine.offset + 4 * i.machine.words.len())
        .max()
        .unwrap_or(0) as u32;
    let fixed_below = addresses.iter().any(|a| a.dynamic.is_none() && a.offset < code_end);
    if fixed_below { lowest } else { lowest.max(code_end & !3) }
}

/// The last slot a stride lookup of root slot `srv_slot` reads: for bindless
/// `ResourceHeap` lookups (`SLOT_STRIDES`) on 1M-capped hosts the bindless
/// null slot, so out-of-cap title indices read stride 0 instead of a dynamic
/// table's stride; the end of the stride table otherwise.
pub(super) fn strides_last(srv_slot: u8) -> u32 {
    use super::super::shader::{SLOT_STRIDES, SLOT_STRIDES_COUNT, bindless_view_heap_limit};
    let b = bindless_view_heap_limit();
    if srv_slot == SLOT_STRIDES && b != 0 { b.min(SLOT_STRIDES_COUNT - 1) } else { SLOT_STRIDES_COUNT - 1 }
}

impl<'a> Lower<'a> {
    /// The table descriptor `src` is, as (root parameter, dword in the
    /// table), when the code loads it from a fixed place in a table: the
    /// load's own place, not the start of the range its used-resource
    /// entry describes (a range of several descriptors starts before most
    /// of them). `None` for a descriptor picked at run time, built in the
    /// code or chosen by control flow.
    pub(super) fn table_place(&self, src: &Source) -> Option<(u8, u32)> {
        let Source::Loaded { load, first } = src else {
            return None;
        };
        let a = self.scalar.get(load)?;
        let rp = self.x.native.layout.get(a.param)?;
        (rp.root == RootType::Table && a.dynamic.is_none())
            .then(|| (rp.slot, a.offset / 4 + u32::from(*first)))
    }

    /// Whether every leaf of `src` is a bindless `ResourceHeap` descriptor
    /// load (never a dynamic per-draw `Table`). Such indices only ever refer
    /// to title slots `[0..count)`, so on 1M-capped hosts they clamp to
    /// [`super::super::shader::bindless_view_heap_limit`] instead of the heap end.
    fn is_bindless_only(&self, src: &Source) -> bool {
        let leaves = src.leaves();
        !leaves.is_empty()
            && leaves.iter().all(|leaf| {
                let (Source::Loaded { load, .. } | Source::Fetched { load, .. }) = leaf else {
                    return false;
                };
                self.scalar
                    .get(load)
                    .and_then(|a| self.x.native.layout.get(a.param))
                    .is_some_and(|p| p.root == RootType::ResourceHeap)
            })
    }

    pub(super) fn heap_clamp(&self, src: &Source, bounded: bool) -> super::super::shader::HeapClamp {
        if bounded {
            super::super::shader::HeapClamp::None
        } else if self.is_bindless_only(src) {
            super::super::shader::HeapClamp::Bindless
        } else {
            super::super::shader::HeapClamp::Heap
        }
    }
}

#[cfg(test)]
mod tests {
    use super::code_table_start;
    use crate::{ir, resource};

    const S_ENDPGM: u32 = 0xBF81_0000;

    /// A program's constant table starts after its instructions, unless a
    /// load at a fixed offset reads below that.
    #[test]
    fn the_code_table_starts_after_the_instructions() {
        // s_nop 0, s_endpgm, then 1,000 dwords of constants.
        let mut words = vec![0xBF80_0000, S_ENDPGM];
        words.extend(0..1000u32);
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let p = ir::build(&code, false, 256).unwrap();
        let at = |offset: u32, dynamic: bool| resource::Address {
            param: resource::CODE,
            offset,
            dynamic: dynamic.then_some(ir::Value(0)),
        };
        let (computed, fixed_after, fixed_inside) = (at(0, true), at(12, false), at(4, false));
        // A load at a computed offset from the code's start: the table is
        // the constants only, not the whole program.
        assert_eq!(code_table_start(&p, &[&computed], 0), 8);
        assert_eq!(code_table_start(&p, &[&computed, &fixed_after], 0), 8);
        // A load at a fixed offset inside the instructions keeps the start.
        assert_eq!(code_table_start(&p, &[&computed, &fixed_inside], 0), 0);
        // Loads past the instructions only: from the lowest of them.
        assert_eq!(code_table_start(&p, &[&fixed_after], 12), 12);
    }
}
