use anchor_lang::prelude::*;

declare_id!("EruRnSKA8ssho7rbEP5BSRmqYA8g443DY9kH8HLxPed9");

#[program]
pub mod parlaliq_solana {
    use super::*;

    pub fn initialize(ctx: Context<Initialize>) -> Result<()> {
        msg!("Greetings from: {:?}", ctx.program_id);
        Ok(())
    }
}

#[derive(Accounts)]
pub struct Initialize {}
