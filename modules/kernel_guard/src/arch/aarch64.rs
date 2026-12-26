use core::arch::asm;

pub fn initial_irq_state(enabled: bool) -> usize {
    const IRQ_MASK: usize = 1 << 7;
    let flags: usize;
    unsafe { asm!("mrs {}, daif", out(reg) flags) };
    if enabled { flags & !IRQ_MASK } else { flags | IRQ_MASK }
}

#[inline]
pub fn local_irq_save_and_disable() -> usize {
    let flags: usize;
    // save `DAIF` flags, mask `I` bit (disable IRQs)
    unsafe { asm!("mrs {}, daif; msr daifset, #2", out(reg) flags) };
    flags
}

#[inline]
pub fn local_irq_restore(flags: usize) {
    unsafe { asm!("msr daif, {}", in(reg) flags) };
}
