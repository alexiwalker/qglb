/* Leaves out what unwinding needs: the profile `small` ends the app at a panic instead.
   Rust's standard library brings these tables along even then. */
SECTIONS { /DISCARD/ : { *(.eh_frame .eh_frame.*) } } INSERT AFTER .rodata;
