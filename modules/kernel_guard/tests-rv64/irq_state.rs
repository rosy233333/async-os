//! Standalone QEMU virt S-mode probe. No OS, scheduler or timer interrupts.
#![no_std]
#![no_main]

#[path = "../src/arch/riscv.rs"]
mod irq;

use core::arch::{asm, global_asm};
use irq::{initial_irq_state, local_irq_restore, local_irq_save_and_disable};

global_asm!(
    ".section .text.entry,\"ax\"",
    ".globl _start",
    "_start:",
    "li sp, 0x81000000",
    "csrw sie, zero",
    "csrci sstatus, 2",
    "tail probe",
);

fn enabled() -> bool {
    let status: usize;
    unsafe { asm!("csrr {}, sstatus", out(reg) status) };
    status & 2 != 0
}

#[no_mangle]
extern "C" fn probe() -> ! {
    for caller in [false, true] {
        for child in [false, true] {
            local_irq_restore(initial_irq_state(caller));
            assert_eq!(enabled(), caller);
            let saved = local_irq_save_and_disable();
            assert!(!enabled());
            local_irq_restore(initial_irq_state(child));
            assert_eq!(enabled(), child);
            let inner = local_irq_save_and_disable();
            let nested = local_irq_save_and_disable();
            local_irq_restore(nested);
            assert!(!enabled());
            local_irq_restore(inner);
            assert_eq!(enabled(), child);
            let suspended = local_irq_save_and_disable();
            assert!(!enabled());
            local_irq_restore(saved);
            assert_eq!(enabled(), caller);
            local_irq_save_and_disable();
            local_irq_restore(suspended);
            assert_eq!(enabled(), child);
            local_irq_save_and_disable();
        }
    }
    finish(b"IRQ PASS\n", 0x5555)
}

#[panic_handler]
fn fail(_: &core::panic::PanicInfo) -> ! {
    finish(b"IRQ FAIL\n", 0x13333)
}

fn finish(message: &[u8], code: u32) -> ! {
    // QEMU virt UART and SiFive test finisher.
    unsafe {
        for &byte in message {
            (0x1000_0000 as *mut u8).write_volatile(byte);
        }
        (0x10_0000 as *mut u32).write_volatile(code);
    }
    loop { core::hint::spin_loop() }
}
