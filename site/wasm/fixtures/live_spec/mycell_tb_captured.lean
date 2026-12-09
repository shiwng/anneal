-- Copyright 2026 The Fuchsia Authors
--
-- Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
-- <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
-- license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
-- This file may not be copied, modified, or distributed except according to
-- those terms.

module
prelude
public import Trusted.MirAst
public import Trusted.MirSemantics.State

@[expose] public section

namespace Captured

abbrev ty_0 : Trusted.MirAst.MirTy :=
  (Trusted.MirAst.MirTy.struct_ (Trusted.MirAst.StructLayout.mk 2898084270 4 2 [0]) [
    (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)
  ])

abbrev ty_1 : Trusted.MirAst.MirTy :=
  (Trusted.MirAst.MirTy.struct_ (Trusted.MirAst.StructLayout.mk 2988322885 4 2 [0]) [
    ty_0
  ])

def body_0 : Trusted.MirAst.Body :=
  {
    argumentCount := 2,
    isUnsafe := false,
    locals := [
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false),
      (Trusted.MirAst.MirTy.ref Trusted.MirAst.Mutability.shared ty_1),
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false),
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false),
      (Trusted.MirAst.MirTy.rawPtr Trusted.MirAst.Mutability.mut (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)),
      (Trusted.MirAst.MirTy.ref Trusted.MirAst.Mutability.shared ty_0),
      (Trusted.MirAst.MirTy.rawPtr Trusted.MirAst.Mutability.mut (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)),
      (Trusted.MirAst.MirTy.ref Trusted.MirAst.Mutability.shared ty_0)
    ],
    basicBlocks := [
      ({
        statements := [
          (Trusted.MirAst.StatementKind.storageLive 3),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 3 []) (Trusted.MirAst.Rvalue.use (Trusted.MirAst.Operand.copy (Trusted.MirAst.Place.mk 2 [])))),
          (Trusted.MirAst.StatementKind.storageLive 4),
          (Trusted.MirAst.StatementKind.storageLive 5),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 5 []) (Trusted.MirAst.Rvalue.ref Trusted.MirAst.Mutability.shared (Trusted.MirAst.Place.mk 1 [Trusted.MirAst.ProjectionElem.deref, (Trusted.MirAst.ProjectionElem.field 0 ty_0)])))
        ],
        terminator := (Trusted.MirAst.TerminatorKind.coreCall (Trusted.MirAst.CoreCallOp.unsafeCellGet (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)) [
            (Trusted.MirAst.Operand.move (Trusted.MirAst.Place.mk 5 []))
          ] (Trusted.MirAst.Place.mk 4 []) (some 1) Trusted.MirAst.UnwindAction.unreachable),
        cleanup := false
      } : Trusted.MirAst.BasicBlock),
      ({
        statements := [
          (Trusted.MirAst.StatementKind.storageDead 5),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 4 [Trusted.MirAst.ProjectionElem.deref]) (Trusted.MirAst.Rvalue.use (Trusted.MirAst.Operand.move (Trusted.MirAst.Place.mk 3 [])))),
          (Trusted.MirAst.StatementKind.storageDead 3),
          (Trusted.MirAst.StatementKind.storageDead 4),
          (Trusted.MirAst.StatementKind.storageLive 6),
          (Trusted.MirAst.StatementKind.storageLive 7),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 7 []) (Trusted.MirAst.Rvalue.ref Trusted.MirAst.Mutability.shared (Trusted.MirAst.Place.mk 1 [Trusted.MirAst.ProjectionElem.deref, (Trusted.MirAst.ProjectionElem.field 0 ty_0)])))
        ],
        terminator := (Trusted.MirAst.TerminatorKind.coreCall (Trusted.MirAst.CoreCallOp.unsafeCellGet (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)) [
            (Trusted.MirAst.Operand.move (Trusted.MirAst.Place.mk 7 []))
          ] (Trusted.MirAst.Place.mk 6 []) (some 2) Trusted.MirAst.UnwindAction.unreachable),
        cleanup := false
      } : Trusted.MirAst.BasicBlock),
      ({
        statements := [
          (Trusted.MirAst.StatementKind.storageDead 7),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 0 []) (Trusted.MirAst.Rvalue.use (Trusted.MirAst.Operand.copy (Trusted.MirAst.Place.mk 6 [Trusted.MirAst.ProjectionElem.deref])))),
          (Trusted.MirAst.StatementKind.storageDead 6)
        ],
        terminator := Trusted.MirAst.TerminatorKind.return_,
        cleanup := false
      } : Trusted.MirAst.BasicBlock)
    ],
    identity := (Trusted.MirAst.stringAppend (_root_.String.ofList [(_root_.Char.ofNat 114), (_root_.Char.ofNat 117), (_root_.Char.ofNat 115), (_root_.Char.ofNat 116), (_root_.Char.ofNat 45), (_root_.Char.ofNat 112), (_root_.Char.ofNat 97), (_root_.Char.ofNat 116), (_root_.Char.ofNat 104), (_root_.Char.ofNat 45), (_root_.Char.ofNat 118), (_root_.Char.ofNat 49), (_root_.Char.ofNat 58), (_root_.Char.ofNat 58), (_root_.Char.ofNat 115), (_root_.Char.ofNat 101)])
      (_root_.String.ofList [(_root_.Char.ofNat 116), (_root_.Char.ofNat 95), (_root_.Char.ofNat 97), (_root_.Char.ofNat 110), (_root_.Char.ofNat 100), (_root_.Char.ofNat 95), (_root_.Char.ofNat 103), (_root_.Char.ofNat 101), (_root_.Char.ofNat 116)])),
    isExternal := false,
    abi := Trusted.MirAst.AbiKind.rust
  }

def body_1 : Trusted.MirAst.Body :=
  {
    argumentCount := 2,
    isUnsafe := false,
    locals := [
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false),
      (Trusted.MirAst.MirTy.ref Trusted.MirAst.Mutability.shared (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)),
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false),
      (Trusted.MirAst.MirTy.rawPtr Trusted.MirAst.Mutability.mut (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)),
      (Trusted.MirAst.MirTy.rawPtr Trusted.MirAst.Mutability.shared (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)),
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)
    ],
    basicBlocks := [
      ({
        statements := [
          (Trusted.MirAst.StatementKind.storageLive 3),
          (Trusted.MirAst.StatementKind.storageLive 4),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 4 []) (Trusted.MirAst.Rvalue.addressOf Trusted.MirAst.Mutability.shared (Trusted.MirAst.Place.mk 1 [Trusted.MirAst.ProjectionElem.deref]))),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 3 []) (Trusted.MirAst.Rvalue.cast Trusted.MirAst.CastKind.ptrToPtr (Trusted.MirAst.Operand.move (Trusted.MirAst.Place.mk 4 [])) (Trusted.MirAst.MirTy.rawPtr Trusted.MirAst.Mutability.mut (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.i32 false)))),
          (Trusted.MirAst.StatementKind.storageDead 4),
          (Trusted.MirAst.StatementKind.storageLive 5),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 5 []) (Trusted.MirAst.Rvalue.use (Trusted.MirAst.Operand.copy (Trusted.MirAst.Place.mk 2 [])))),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 3 [Trusted.MirAst.ProjectionElem.deref]) (Trusted.MirAst.Rvalue.use (Trusted.MirAst.Operand.move (Trusted.MirAst.Place.mk 5 [])))),
          (Trusted.MirAst.StatementKind.storageDead 5),
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 0 []) (Trusted.MirAst.Rvalue.use (Trusted.MirAst.Operand.copy (Trusted.MirAst.Place.mk 1 [Trusted.MirAst.ProjectionElem.deref])))),
          (Trusted.MirAst.StatementKind.storageDead 3)
        ],
        terminator := Trusted.MirAst.TerminatorKind.return_,
        cleanup := false
      } : Trusted.MirAst.BasicBlock)
    ],
    identity := (Trusted.MirAst.stringAppend (_root_.String.ofList [(_root_.Char.ofNat 114), (_root_.Char.ofNat 117), (_root_.Char.ofNat 115), (_root_.Char.ofNat 116), (_root_.Char.ofNat 45), (_root_.Char.ofNat 112), (_root_.Char.ofNat 97), (_root_.Char.ofNat 116), (_root_.Char.ofNat 104), (_root_.Char.ofNat 45), (_root_.Char.ofNat 118), (_root_.Char.ofNat 49), (_root_.Char.ofNat 58), (_root_.Char.ofNat 58), (_root_.Char.ofNat 115), (_root_.Char.ofNat 101)])
      (Trusted.MirAst.stringAppend (_root_.String.ofList [(_root_.Char.ofNat 116), (_root_.Char.ofNat 95), (_root_.Char.ofNat 97), (_root_.Char.ofNat 110), (_root_.Char.ofNat 100), (_root_.Char.ofNat 95), (_root_.Char.ofNat 103), (_root_.Char.ofNat 101), (_root_.Char.ofNat 116), (_root_.Char.ofNat 95), (_root_.Char.ofNat 110), (_root_.Char.ofNat 111), (_root_.Char.ofNat 95), (_root_.Char.ofNat 117), (_root_.Char.ofNat 110), (_root_.Char.ofNat 115)])
        (_root_.String.ofList [(_root_.Char.ofNat 97), (_root_.Char.ofNat 102), (_root_.Char.ofNat 101), (_root_.Char.ofNat 99), (_root_.Char.ofNat 101), (_root_.Char.ofNat 108), (_root_.Char.ofNat 108)]))),
    isExternal := false,
    abi := Trusted.MirAst.AbiKind.rust
  }

def program : Trusted.MirAst.Program :=
  {
    pointerWidthBits := 64,
    mirProfileVersion := 3,
    scope := Trusted.MirAst.VerificationScope.unit,
    entryDefId := 0,
    bodies := [
      body_0,
      body_1
    ],
    overflowChecks := false,
    panicStrategy := Trusted.MirAst.PanicStrategy.abort,
    hasLocalPanicHandler := false
  }

def tbProgramMeta : Trusted.MirSemantics.TbProgramMeta :=
  { bodyMeta := [(0, { localFacts := [(1, { isFreeze := false, isUnpin := true, isUnsafeUnpin := true, freezeSpans := [], isDynTrait := false }), (5, { isFreeze := false, isUnpin := true, isUnsafeUnpin := true, freezeSpans := [], isDynTrait := false }), (7, { isFreeze := false, isUnpin := true, isUnsafeUnpin := true, freezeSpans := [], isDynTrait := false })] })] }

end Captured

end
