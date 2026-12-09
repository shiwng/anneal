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

@[expose] public section

namespace Captured

def body_0 : Trusted.MirAst.Body :=
  {
    argumentCount := 1,
    isUnsafe := false,
    locals := [
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.isize false),
      (Trusted.MirAst.MirTy.int Trusted.MirAst.IntWidth.isize false)
    ],
    basicBlocks := [
      ({
        statements := [
          (Trusted.MirAst.StatementKind.assign (Trusted.MirAst.Place.mk 0 []) (Trusted.MirAst.Rvalue.use (Trusted.MirAst.Operand.copy (Trusted.MirAst.Place.mk 1 []))))
        ],
        terminator := Trusted.MirAst.TerminatorKind.return_,
        cleanup := false
      } : Trusted.MirAst.BasicBlock)
    ],
    identity := (Trusted.MirAst.stringAppend (_root_.String.ofList [(_root_.Char.ofNat 114), (_root_.Char.ofNat 117), (_root_.Char.ofNat 115), (_root_.Char.ofNat 116), (_root_.Char.ofNat 45), (_root_.Char.ofNat 112), (_root_.Char.ofNat 97), (_root_.Char.ofNat 116), (_root_.Char.ofNat 104), (_root_.Char.ofNat 45), (_root_.Char.ofNat 118), (_root_.Char.ofNat 49), (_root_.Char.ofNat 58), (_root_.Char.ofNat 58), (_root_.Char.ofNat 102), (_root_.Char.ofNat 114)])
      (_root_.String.ofList [(_root_.Char.ofNat 111), (_root_.Char.ofNat 109), (_root_.Char.ofNat 95), (_root_.Char.ofNat 101), (_root_.Char.ofNat 108), (_root_.Char.ofNat 101), (_root_.Char.ofNat 109), (_root_.Char.ofNat 95), (_root_.Char.ofNat 99), (_root_.Char.ofNat 111), (_root_.Char.ofNat 117), (_root_.Char.ofNat 110), (_root_.Char.ofNat 116)])),
    isExternal := false
  }

def program : Trusted.MirAst.Program :=
  {
    pointerWidthBits := 64,
    mirProfileVersion := 1,
    scope := Trusted.MirAst.VerificationScope.unit,
    entryDefId := 0,
    bodies := [body_0],
    overflowChecks := false,
    panicStrategy := Trusted.MirAst.PanicStrategy.abort,
    hasLocalPanicHandler := false
  }

end Captured

end
