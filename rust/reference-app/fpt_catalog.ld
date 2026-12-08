/* Copyright 2026 Mist Tecnologia LTDA. All rights reserved. */
/* SPDX-License-Identifier: Apache-2.0 */

/* Keeps the catalog of Forkpoint assertions the Rust crates record, which nothing
   references, in the ELF without loading it: fpt reads it from the file. Added to the
   platform's linker script when BUILD_FORKPOINT is on. */
SECTIONS
{
    .fpt_catalog (INFO) : { KEEP(*(.fpt_catalog)) }
}
