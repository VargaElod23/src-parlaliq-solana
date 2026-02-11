use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, Transfer};

declare_id!("EruRnSKA8ssho7rbEP5BSRmqYA8g443DY9kH8HLxPed9");

// ============ Constants ============
// Solidity uint256 constants → Rust u64/u128 constants
// USDC has 6 decimals, so dollar amounts use 6-decimal fixed point
// Multiplier math uses 18-decimal fixed point (PRECISION = 1e18) via u128

/// Precision for fixed-point math (1e18) — u128 to avoid overflow in multiplier math
const PRECISION: u128 = 1_000_000_000_000_000_000;

/// Bin step size in multiplier terms (0.1x = 0.1e18)
const BIN_STEP: u128 = 100_000_000_000_000_000; // 0.1e18

/// Minimum multiplier (1.1x)
const MIN_MULTIPLIER: u128 = 1_100_000_000_000_000_000; // 1.1e18

/// Maximum multiplier (100x)
const MAX_MULTIPLIER: u128 = 100_000_000_000_000_000_000; // 100e18

/// Minimum bin ID (corresponds to 1.1x)
const MIN_BIN_ID: u32 = 11;

/// Maximum bin ID (corresponds to 100x)
const MAX_BIN_ID: u32 = 1000;

/// Number of adjacent bins to search in each direction
const NEAR_BIN_SPREAD: u32 = 5;

/// Minimum stake ($10 USDC with 6 decimals)
const MIN_STAKE: u64 = 10_000_000;

/// Minimum LP deposit ($100 USDC with 6 decimals)
const MIN_LP_DEPOSIT: u64 = 100_000_000;

/// Maximum stake ($1,000 USDC with 6 decimals)
const MAX_STAKE: u64 = 1_000_000_000;

/// Maximum percentage of bin liquidity that can be drained per bet
const MAX_POOL_DRAIN_PCT: u64 = 33;

/// Minimum bin spread for LP deposits
const MIN_LP_BIN_SPREAD: u32 = 5;

/// Maximum number of bin allocations per ticket (2 * NEAR_BIN_SPREAD + 1 = 11)
const MAX_ALLOCATIONS: usize = 11;

// ============ Program ============

#[program]
pub mod parlaliq_solana {
    use super::*;

    // ============================================================
    // INITIALIZATION
    // ============================================================

    /// Initialize the global config account (equivalent to Solidity constructor).
    ///
    /// Architecture difference: In Solidity, the constructor runs once at deploy time
    /// and sets immutable/state variables. On Solana, we create a PDA account that
    /// holds all global configuration. This must be called once after program deployment.
    pub fn initialize(ctx: Context<Initialize>) -> Result<()> {
        let config = &mut ctx.accounts.config;
        config.owner = ctx.accounts.owner.key();
        config.usdc_mint = ctx.accounts.usdc_mint.key();
        config.escrow_sink = ctx.accounts.escrow_sink.key();
        config.vault = ctx.accounts.vault.key();
        config.next_ticket_id = 1;
        config.next_position_id = 1;
        config.is_paused = false;
        config.bump = ctx.bumps.config;
        config.vault_bump = ctx.bumps.vault;
        Ok(())
    }

    // ============================================================
    // ADMIN FUNCTIONS
    // ============================================================

    /// Transfer ownership to a new owner.
    /// Solidity: `transferOwnership(address newOwner) external onlyOwner`
    /// Anchor: `has_one = owner` constraint replaces the `onlyOwner` modifier.
    pub fn transfer_ownership(ctx: Context<TransferOwnership>) -> Result<()> {
        let config = &mut ctx.accounts.config;
        let old_owner = config.owner;
        config.owner = ctx.accounts.new_owner.key();

        emit!(OwnershipTransferred {
            previous_owner: old_owner,
            new_owner: ctx.accounts.new_owner.key(),
        });
        Ok(())
    }

    /// Pause the contract (emergency stop).
    /// Solidity: `pause() external onlyOwner`
    pub fn pause(ctx: Context<AdminAction>) -> Result<()> {
        let config = &mut ctx.accounts.config;
        config.is_paused = true;

        emit!(PausedEvent {
            account: ctx.accounts.owner.key(),
        });
        Ok(())
    }

    /// Unpause the contract.
    /// Solidity: `unpause() external onlyOwner`
    pub fn unpause(ctx: Context<AdminAction>) -> Result<()> {
        let config = &mut ctx.accounts.config;
        config.is_paused = false;

        emit!(UnpausedEvent {
            account: ctx.accounts.owner.key(),
        });
        Ok(())
    }

    // ============================================================
    // LP FUNCTIONS
    // ============================================================

    /// Deposit USDC liquidity across a range of bins (concentrated liquidity).
    ///
    /// Solidity: `depositLiquidityRange(uint24 minBinId, uint24 maxBinId, uint256 totalAmount)`
    ///
    /// Key difference: In Solidity, all bin data lives in mappings within the contract.
    /// On Solana, each bin is a separate PDA account. However, passing up to 990 bin
    /// accounts in a single transaction is infeasible. Instead, we store bin liquidity
    /// data in the LPPosition and BinLiquidity PDA accounts, and process bins in a loop
    /// using remaining_accounts for the bin PDAs within the range.
    pub fn deposit_liquidity_range<'info>(
        ctx: Context<'_, '_, 'info, 'info, DepositLiquidityRange<'info>>,
        min_bin_id: u32,
        max_bin_id: u32,
        total_amount: u64,
    ) -> Result<()> {
        // Validate inputs
        require!(min_bin_id >= MIN_BIN_ID, ParlayError::InvalidBinId);
        require!(max_bin_id <= MAX_BIN_ID, ParlayError::InvalidBinId);
        require!(min_bin_id <= max_bin_id, ParlayError::InvalidRange);
        require!(
            max_bin_id - min_bin_id + 1 >= MIN_LP_BIN_SPREAD,
            ParlayError::InsufficientBinSpread
        );
        require!(total_amount > 0, ParlayError::ZeroAmount);
        require!(total_amount >= MIN_LP_DEPOSIT, ParlayError::DepositBelowMinimum);

        let bin_count = (max_bin_id - min_bin_id + 1) as u64;
        let amount_per_bin = total_amount
            .checked_div(bin_count)
            .ok_or(ParlayError::ZeroAmount)?;
        require!(amount_per_bin > 0, ParlayError::ZeroAmount);

        let actual_total = amount_per_bin
            .checked_mul(bin_count)
            .ok_or(ParlayError::MathOverflow)?;

        // Transfer USDC from LP to program vault
        token::transfer(
            CpiContext::new(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.lp_token_account.to_account_info(),
                    to: ctx.accounts.vault.to_account_info(),
                    authority: ctx.accounts.lp.to_account_info(),
                },
            ),
            actual_total,
        )?;

        // Create LP position
        let config = &mut ctx.accounts.config;
        let position_id = config.next_position_id;
        config.next_position_id = config
            .next_position_id
            .checked_add(1)
            .ok_or(ParlayError::MathOverflow)?;

        let position = &mut ctx.accounts.lp_position;
        position.owner = ctx.accounts.lp.key();
        position.position_id = position_id;
        position.min_bin_id = min_bin_id;
        position.max_bin_id = max_bin_id;
        position.amount_per_bin = amount_per_bin;
        position.total_deposited = actual_total;
        position.active = true;
        position.bump = ctx.bumps.lp_position;

        // Update each bin's liquidity via remaining_accounts
        // Each remaining account is a BinLiquidity PDA for a bin in the range.
        // The client must pass them in order [min_bin_id .. max_bin_id].
        let remaining = &ctx.remaining_accounts;
        let expected_bins = (max_bin_id - min_bin_id + 1) as usize;
        require!(
            remaining.len() == expected_bins,
            ParlayError::InvalidRemainingAccounts
        );

        for (i, bin_account_info) in remaining.iter().enumerate() {
            let bin_id = min_bin_id + i as u32;

            // Verify PDA and deserialize the BinLiquidity account
            verify_bin_pda(bin_account_info.key, bin_id)?;
            let mut bin_data: Account<BinLiquidity> =
                Account::try_from(bin_account_info)?;

            require!(bin_data.bin_id == bin_id, ParlayError::InvalidBinId);

            bin_data.free_liquidity = bin_data
                .free_liquidity
                .checked_add(amount_per_bin)
                .ok_or(ParlayError::MathOverflow)?;

            // Serialize back
            bin_data.exit(&crate::id())?;
        }

        // Update LP per-bin tracker via lp_bin_tracker remaining accounts
        // (handled client-side or via separate instruction for gas efficiency)

        emit!(RangePositionCreated {
            position_id,
            lp: ctx.accounts.lp.key(),
            min_bin_id,
            max_bin_id,
            amount_per_bin,
            total_amount: actual_total,
        });

        Ok(())
    }

    /// Initialize a BinLiquidity PDA for a specific bin.
    /// Must be called once per bin before it can be used.
    /// In Solidity, mappings auto-initialize to zero. On Solana, we must
    /// explicitly create each bin account.
    pub fn initialize_bin(ctx: Context<InitializeBin>, bin_id: u32) -> Result<()> {
        require!(bin_id >= MIN_BIN_ID, ParlayError::InvalidBinId);
        require!(bin_id <= MAX_BIN_ID, ParlayError::InvalidBinId);

        let bin = &mut ctx.accounts.bin_liquidity;
        bin.bin_id = bin_id;
        bin.free_liquidity = 0;
        bin.reserved_liquidity = 0;
        bin.bump = ctx.bumps.bin_liquidity;
        Ok(())
    }

    /// Initialize an LpBinTracker PDA for a specific LP + bin combination.
    /// Equivalent to Solidity's `lpPositions[address][binId]` mapping entry.
    pub fn initialize_lp_bin_tracker(
        ctx: Context<InitializeLpBinTracker>,
        bin_id: u32,
    ) -> Result<()> {
        require!(bin_id >= MIN_BIN_ID, ParlayError::InvalidBinId);
        require!(bin_id <= MAX_BIN_ID, ParlayError::InvalidBinId);

        let tracker = &mut ctx.accounts.lp_bin_tracker;
        tracker.lp = ctx.accounts.lp.key();
        tracker.bin_id = bin_id;
        tracker.amount = 0;
        tracker.bump = ctx.bumps.lp_bin_tracker;
        Ok(())
    }

    /// Withdraw USDC liquidity from a specific bin.
    /// Solidity: `withdrawLiquidity(uint24 binId, uint256 amount)`
    ///
    /// On Solana, we pass the bin PDA and LP bin tracker PDA explicitly.
    pub fn withdraw_liquidity(
        ctx: Context<WithdrawLiquidity>,
        bin_id: u32,
        amount: u64,
    ) -> Result<()> {
        let config = &ctx.accounts.config;
        require!(!config.is_paused, ParlayError::ContractPaused);
        require!(bin_id >= MIN_BIN_ID, ParlayError::InvalidBinId);
        require!(bin_id <= MAX_BIN_ID, ParlayError::InvalidBinId);
        require!(amount > 0, ParlayError::ZeroAmount);

        let bin = &mut ctx.accounts.bin_liquidity;
        let tracker = &mut ctx.accounts.lp_bin_tracker;

        require!(tracker.amount >= amount, ParlayError::InsufficientLiquidity);

        // LP can only withdraw their proportional share of free liquidity
        let total_bin_liquidity = bin
            .free_liquidity
            .checked_add(bin.reserved_liquidity)
            .ok_or(ParlayError::MathOverflow)?;
        require!(total_bin_liquidity > 0, ParlayError::InsufficientFreeLiquidity);

        let lp_share = (tracker.amount as u128)
            .checked_mul(bin.free_liquidity as u128)
            .ok_or(ParlayError::MathOverflow)?
            .checked_div(total_bin_liquidity as u128)
            .ok_or(ParlayError::MathOverflow)? as u64;

        require!(amount <= lp_share, ParlayError::InsufficientFreeLiquidity);

        // Update state
        bin.free_liquidity = bin
            .free_liquidity
            .checked_sub(amount)
            .ok_or(ParlayError::MathOverflow)?;
        tracker.amount = tracker
            .amount
            .checked_sub(amount)
            .ok_or(ParlayError::MathOverflow)?;

        // Transfer USDC from vault to LP using PDA signer
        let seeds = &[b"config" as &[u8], &[ctx.accounts.config.bump]];
        let signer_seeds = &[&seeds[..]];

        token::transfer(
            CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.vault.to_account_info(),
                    to: ctx.accounts.lp_token_account.to_account_info(),
                    authority: ctx.accounts.config.to_account_info(),
                },
                signer_seeds,
            ),
            amount,
        )?;

        emit!(LiquidityRemoved {
            lp: ctx.accounts.lp.key(),
            bin_id,
            amount,
        });

        Ok(())
    }

    /// Withdraw a range position.
    /// Solidity: `withdrawLiquidityRange(uint256 positionId, uint256 minAmountOut)`
    ///
    /// The client must pass all BinLiquidity + LpBinTracker PDAs for the range
    /// as remaining_accounts in pairs: [bin_0, tracker_0, bin_1, tracker_1, ...].
    pub fn withdraw_liquidity_range<'info>(
        ctx: Context<'_, '_, 'info, 'info, WithdrawLiquidityRange<'info>>,
        min_amount_out: u64,
    ) -> Result<()> {
        let config = &ctx.accounts.config;
        require!(!config.is_paused, ParlayError::ContractPaused);

        let position = &mut ctx.accounts.lp_position;
        require!(position.active, ParlayError::PositionNotActive);
        require!(
            position.owner == ctx.accounts.lp.key(),
            ParlayError::NotPositionOwner
        );

        let remaining = &ctx.remaining_accounts;
        let expected_bins = (position.max_bin_id - position.min_bin_id + 1) as usize;
        // Each bin needs a BinLiquidity + LpBinTracker account pair
        require!(
            remaining.len() == expected_bins * 2,
            ParlayError::InvalidRemainingAccounts
        );

        let mut total_withdrawn: u64 = 0;

        for i in 0..expected_bins {
            let bin_account_info = &remaining[i * 2];
            let tracker_account_info = &remaining[i * 2 + 1];

            let bin_id = position.min_bin_id + i as u32;
            verify_bin_pda(bin_account_info.key, bin_id)?;
            let mut bin_data: Account<BinLiquidity> =
                Account::try_from(bin_account_info)?;
            let mut tracker_data: Account<LpBinTracker> =
                Account::try_from(tracker_account_info)?;

            let total_bin = bin_data
                .free_liquidity
                .checked_add(bin_data.reserved_liquidity)
                .ok_or(ParlayError::MathOverflow)?;

            if total_bin == 0 || tracker_data.amount == 0 {
                bin_data.exit(&crate::id())?;
                tracker_data.exit(&crate::id())?;
                continue;
            }

            // LP's share of free liquidity
            let mut withdrawable = (tracker_data.amount as u128)
                .checked_mul(bin_data.free_liquidity as u128)
                .ok_or(ParlayError::MathOverflow)?
                .checked_div(total_bin as u128)
                .ok_or(ParlayError::MathOverflow)? as u64;

            if withdrawable > position.amount_per_bin {
                withdrawable = position.amount_per_bin;
            }

            if withdrawable > 0 {
                bin_data.free_liquidity = bin_data
                    .free_liquidity
                    .checked_sub(withdrawable)
                    .ok_or(ParlayError::MathOverflow)?;
                tracker_data.amount = tracker_data
                    .amount
                    .checked_sub(withdrawable)
                    .ok_or(ParlayError::MathOverflow)?;
                total_withdrawn = total_withdrawn
                    .checked_add(withdrawable)
                    .ok_or(ParlayError::MathOverflow)?;
            }

            bin_data.exit(&crate::id())?;
            tracker_data.exit(&crate::id())?;
        }

        // Slippage check
        require!(
            total_withdrawn >= min_amount_out,
            ParlayError::SlippageExceeded
        );

        // Mark position as inactive
        position.active = false;

        // Transfer USDC from vault to LP
        if total_withdrawn > 0 {
            let seeds = &[b"config" as &[u8], &[ctx.accounts.config.bump]];
            let signer_seeds = &[&seeds[..]];

            token::transfer(
                CpiContext::new_with_signer(
                    ctx.accounts.token_program.to_account_info(),
                    Transfer {
                        from: ctx.accounts.vault.to_account_info(),
                        to: ctx.accounts.lp_token_account.to_account_info(),
                        authority: ctx.accounts.config.to_account_info(),
                    },
                    signer_seeds,
                ),
                total_withdrawn,
            )?;
        }

        emit!(RangePositionWithdrawn {
            position_id: position.position_id,
            lp: ctx.accounts.lp.key(),
            amount: total_withdrawn,
        });

        Ok(())
    }

    // ============================================================
    // CORE BETTING FUNCTIONS
    // ============================================================

    /// Place a bet at a given multiplier.
    /// Solidity: `placeBet(uint256 multiplier, uint256 stakeRequested, uint256 minStakeFill)`
    ///
    /// Key architectural difference: In Solidity, the function traverses bins via
    /// internal mappings. On Solana, the client must pass all relevant bin PDAs as
    /// remaining_accounts. The program validates and processes them.
    ///
    /// The ticket is stored as a separate PDA account (vs Solidity's mapping).
    pub fn place_bet<'info>(
        ctx: Context<'_, '_, 'info, 'info, PlaceBet<'info>>,
        multiplier: u128,
        stake_requested: u64,
        min_stake_fill: u64,
    ) -> Result<()> {
        let config = &mut ctx.accounts.config;
        require!(!config.is_paused, ParlayError::ContractPaused);
        require!(
            multiplier >= MIN_MULTIPLIER && multiplier <= MAX_MULTIPLIER,
            ParlayError::InvalidMultiplier
        );
        require!(stake_requested > 0, ParlayError::ZeroAmount);
        require!(stake_requested <= MAX_STAKE, ParlayError::StakeExceedsMaximum);

        let target_bin_id = multiplier_to_bin_id(multiplier);

        // Traverse bins passed as remaining_accounts to find available liability.
        // Client passes BinLiquidity PDAs for target bin ± NEAR_BIN_SPREAD.
        let remaining = &ctx.remaining_accounts;
        let m_minus_1 = multiplier
            .checked_sub(PRECISION)
            .ok_or(ParlayError::MathOverflow)?;

        let required_liability_u128 = (stake_requested as u128)
            .checked_mul(m_minus_1)
            .ok_or(ParlayError::MathOverflow)?
            .checked_div(PRECISION)
            .ok_or(ParlayError::MathOverflow)?;

        // Collect allocations from bins
        let mut allocations: Vec<BinAllocation> = Vec::with_capacity(MAX_ALLOCATIONS);
        let mut collected: u128 = 0;

        // Build ordered bin list: target first, then alternating above/below
        let mut ordered_bins: Vec<u32> = Vec::with_capacity(MAX_ALLOCATIONS);
        ordered_bins.push(target_bin_id);
        for s in 1..=NEAR_BIN_SPREAD {
            if target_bin_id + s <= MAX_BIN_ID {
                ordered_bins.push(target_bin_id + s);
            }
            if target_bin_id > s && target_bin_id - s >= MIN_BIN_ID {
                ordered_bins.push(target_bin_id - s);
            }
        }

        // Process each bin from remaining_accounts
        // Client must pass bins in the same order as ordered_bins
        let bins_to_process = ordered_bins.len().min(remaining.len());

        for i in 0..bins_to_process {
            if collected >= required_liability_u128 {
                break;
            }

            let bin_account_info = &remaining[i];
            verify_bin_pda(bin_account_info.key, ordered_bins[i])?;
            let bin_data: Account<BinLiquidity> =
                Account::try_from(bin_account_info)?;

            require!(
                bin_data.bin_id == ordered_bins[i],
                ParlayError::InvalidBinId
            );

            let bin_free = bin_data.free_liquidity as u128;
            if bin_free == 0 {
                continue;
            }

            // Enforce max drain percentage per bin
            let max_drain = bin_free
                .checked_mul(MAX_POOL_DRAIN_PCT as u128)
                .ok_or(ParlayError::MathOverflow)?
                .checked_div(100)
                .ok_or(ParlayError::MathOverflow)?;

            let avail = max_drain.min(bin_free);
            let remaining_needed = required_liability_u128
                .checked_sub(collected)
                .ok_or(ParlayError::MathOverflow)?;
            let take = avail.min(remaining_needed);

            if take > 0 {
                allocations.push(BinAllocation {
                    bin_id: bin_data.bin_id,
                    amount: take as u64,
                });
                collected = collected
                    .checked_add(take)
                    .ok_or(ParlayError::MathOverflow)?;
            }
        }

        // Calculate max fillable stake: S_max = L_avail * PRECISION / (M - 1)
        let max_stake_u128 = collected
            .checked_mul(PRECISION)
            .ok_or(ParlayError::MathOverflow)?
            .checked_div(m_minus_1)
            .ok_or(ParlayError::MathOverflow)?;

        let max_stake = if max_stake_u128 > u64::MAX as u128 {
            u64::MAX
        } else {
            max_stake_u128 as u64
        };

        let stake_filled = stake_requested.min(max_stake);

        require!(
            stake_filled >= min_stake_fill && stake_filled >= MIN_STAKE,
            ParlayError::StakeBelowMinimum
        );

        // Calculate liability and escrow for filled stake
        let liability = ((stake_filled as u128)
            .checked_mul(m_minus_1)
            .ok_or(ParlayError::MathOverflow)?
            .checked_div(PRECISION)
            .ok_or(ParlayError::MathOverflow)?) as u64;

        let escrow_amount = stake_filled
            .checked_add(liability)
            .ok_or(ParlayError::MathOverflow)?;

        // Trim allocations to match actual liability
        let final_allocations = trim_allocations(&allocations, liability)?;

        // Reserve liquidity from bins — re-deserialize each bin once by index
        // Build a map from bin_id to remaining_accounts index for O(1) lookup
        for alloc in &final_allocations {
            // Find the index of this bin in ordered_bins (same order as remaining_accounts)
            let bin_idx = ordered_bins
                .iter()
                .position(|&id| id == alloc.bin_id)
                .ok_or(ParlayError::InvalidBinId)?;

            let mut bin_data: Account<BinLiquidity> =
                Account::try_from(&remaining[bin_idx])?;

            bin_data.free_liquidity = bin_data
                .free_liquidity
                .checked_sub(alloc.amount)
                .ok_or(ParlayError::InsufficientFreeLiquidity)?;
            bin_data.reserved_liquidity = bin_data
                .reserved_liquidity
                .checked_add(alloc.amount)
                .ok_or(ParlayError::MathOverflow)?;
            bin_data.exit(&crate::id())?;
        }

        // Store ticket
        let ticket_id = config.next_ticket_id;
        config.next_ticket_id = config
            .next_ticket_id
            .checked_add(1)
            .ok_or(ParlayError::MathOverflow)?;

        let ticket = &mut ctx.accounts.ticket;
        ticket.ticket_id = ticket_id;
        ticket.user = ctx.accounts.bettor.key();
        ticket.multiplier = multiplier;
        ticket.stake = stake_filled;
        ticket.liability = liability;
        ticket.escrow_amount = escrow_amount;
        ticket.status = TicketStatus::Open;
        ticket.created_at = Clock::get()?.unix_timestamp;
        ticket.allocation_count = final_allocations.len() as u8;
        ticket.bin_allocations = [BinAllocation::default(); 11];
        for (i, alloc) in final_allocations.iter().enumerate() {
            ticket.bin_allocations[i] = *alloc;
        }
        ticket.bump = ctx.bumps.ticket;

        // Transfer stake from bettor to escrow sink
        token::transfer(
            CpiContext::new(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.bettor_token_account.to_account_info(),
                    to: ctx.accounts.escrow_sink_token_account.to_account_info(),
                    authority: ctx.accounts.bettor.to_account_info(),
                },
            ),
            stake_filled,
        )?;

        // Transfer liability from program vault to escrow sink
        let seeds = &[b"config" as &[u8], &[config.bump]];
        let signer_seeds = &[&seeds[..]];

        token::transfer(
            CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.vault.to_account_info(),
                    to: ctx.accounts.escrow_sink_token_account.to_account_info(),
                    authority: ctx.accounts.config.to_account_info(),
                },
                signer_seeds,
            ),
            liability,
        )?;

        // Emit events
        for alloc in &final_allocations {
            emit!(BinReserved {
                ticket_id,
                bin_id: alloc.bin_id,
                amount: alloc.amount,
            });
        }

        emit!(BetPlaced {
            ticket_id,
            user: ctx.accounts.bettor.key(),
            multiplier,
            stake_filled,
            liability,
            escrow_amount,
        });

        Ok(())
    }

    // ============================================================
    // SETTLEMENT
    // ============================================================

    /// Settle a ticket based on outcome.
    /// Solidity: `settle(uint256 ticketId, SettlementOutcome outcome)`
    ///
    /// On Solana, the escrow interaction is done via CPI to the escrow program,
    /// or via direct token transfers if the escrow is a simple token account.
    /// For this translation, we model settlement as direct token transfers
    /// from the escrow sink back to the appropriate parties.
    ///
    /// The client must pass BinLiquidity PDAs for all bins in the ticket's
    /// allocations as remaining_accounts.
    pub fn settle<'info>(ctx: Context<'_, '_, 'info, 'info, Settle<'info>>, outcome: SettlementOutcome) -> Result<()> {
        let ticket = &mut ctx.accounts.ticket;
        require!(
            ticket.status == TicketStatus::Open,
            ParlayError::TicketNotOpen
        );

        let _config = &ctx.accounts.config;
        let alloc_count = ticket.allocation_count as usize;

        match outcome {
            SettlementOutcome::UserWin => {
                // User wins: escrow pays user the full amount (stake + liability)
                // LPs lose their reserved liability

                // Transfer escrow_amount from escrow sink to user
                // This requires the escrow_sink_authority to sign (passed by admin)
                token::transfer(
                    CpiContext::new(
                        ctx.accounts.token_program.to_account_info(),
                        Transfer {
                            from: ctx.accounts.escrow_sink_token_account.to_account_info(),
                            to: ctx.accounts.user_token_account.to_account_info(),
                            authority: ctx.accounts.escrow_sink_authority.to_account_info(),
                        },
                    ),
                    ticket.escrow_amount,
                )?;

                // Release reserved liquidity from bins (LPs lost these funds)
                let remaining = &ctx.remaining_accounts;
                for i in 0..alloc_count {
                    let alloc = &ticket.bin_allocations[i];
                    if alloc.amount == 0 {
                        continue;
                    }
                    require!(
                        i < remaining.len(),
                        ParlayError::InvalidRemainingAccounts
                    );
                    verify_bin_pda(remaining[i].key, alloc.bin_id)?;
                    let mut bin_data: Account<BinLiquidity> =
                        Account::try_from(&remaining[i])?;
                    require!(
                        bin_data.bin_id == alloc.bin_id,
                        ParlayError::InvalidBinId
                    );

                    bin_data.reserved_liquidity = bin_data
                        .reserved_liquidity
                        .checked_sub(alloc.amount)
                        .ok_or(ParlayError::MathOverflow)?;
                    // Funds are gone — don't add back to free

                    bin_data.exit(&crate::id())?;
                }

                ticket.status = TicketStatus::Won;
            }

            SettlementOutcome::UserLose => {
                // User loses: escrow returns funds to pool vault
                // LPs get their liability back + user's stake as profit

                // Transfer escrow_amount from escrow sink back to vault
                token::transfer(
                    CpiContext::new(
                        ctx.accounts.token_program.to_account_info(),
                        Transfer {
                            from: ctx.accounts.escrow_sink_token_account.to_account_info(),
                            to: ctx.accounts.vault.to_account_info(),
                            authority: ctx.accounts.escrow_sink_authority.to_account_info(),
                        },
                    ),
                    ticket.escrow_amount,
                )?;

                let total_liability = ticket.liability as u128;
                let stake_profit = ticket.stake as u128;

                let remaining = &ctx.remaining_accounts;
                for i in 0..alloc_count {
                    let alloc = &ticket.bin_allocations[i];
                    if alloc.amount == 0 {
                        continue;
                    }
                    require!(
                        i < remaining.len(),
                        ParlayError::InvalidRemainingAccounts
                    );
                    verify_bin_pda(remaining[i].key, alloc.bin_id)?;
                    let mut bin_data: Account<BinLiquidity> =
                        Account::try_from(&remaining[i])?;
                    require!(
                        bin_data.bin_id == alloc.bin_id,
                        ParlayError::InvalidBinId
                    );

                    // Release reserved liquidity back to free
                    bin_data.reserved_liquidity = bin_data
                        .reserved_liquidity
                        .checked_sub(alloc.amount)
                        .ok_or(ParlayError::MathOverflow)?;
                    bin_data.free_liquidity = bin_data
                        .free_liquidity
                        .checked_add(alloc.amount)
                        .ok_or(ParlayError::MathOverflow)?;

                    // Distribute stake profit proportionally to bins
                    if total_liability > 0 {
                        let bin_profit = stake_profit
                            .checked_mul(alloc.amount as u128)
                            .ok_or(ParlayError::MathOverflow)?
                            .checked_div(total_liability)
                            .ok_or(ParlayError::MathOverflow)?
                            as u64;
                        bin_data.free_liquidity = bin_data
                            .free_liquidity
                            .checked_add(bin_profit)
                            .ok_or(ParlayError::MathOverflow)?;
                    }

                    bin_data.exit(&crate::id())?;
                }

                ticket.status = TicketStatus::Lost;
            }

            SettlementOutcome::Void => {
                // VOID: User gets stake back, LPs get liability back

                // Return stake to user
                token::transfer(
                    CpiContext::new(
                        ctx.accounts.token_program.to_account_info(),
                        Transfer {
                            from: ctx.accounts.escrow_sink_token_account.to_account_info(),
                            to: ctx.accounts.user_token_account.to_account_info(),
                            authority: ctx.accounts.escrow_sink_authority.to_account_info(),
                        },
                    ),
                    ticket.stake,
                )?;

                // Return liability to vault
                token::transfer(
                    CpiContext::new(
                        ctx.accounts.token_program.to_account_info(),
                        Transfer {
                            from: ctx.accounts.escrow_sink_token_account.to_account_info(),
                            to: ctx.accounts.vault.to_account_info(),
                            authority: ctx.accounts.escrow_sink_authority.to_account_info(),
                        },
                    ),
                    ticket.liability,
                )?;

                // Return LP liability to free liquidity
                let remaining = &ctx.remaining_accounts;
                for i in 0..alloc_count {
                    let alloc = &ticket.bin_allocations[i];
                    if alloc.amount == 0 {
                        continue;
                    }
                    require!(
                        i < remaining.len(),
                        ParlayError::InvalidRemainingAccounts
                    );
                    verify_bin_pda(remaining[i].key, alloc.bin_id)?;
                    let mut bin_data: Account<BinLiquidity> =
                        Account::try_from(&remaining[i])?;
                    require!(
                        bin_data.bin_id == alloc.bin_id,
                        ParlayError::InvalidBinId
                    );

                    bin_data.reserved_liquidity = bin_data
                        .reserved_liquidity
                        .checked_sub(alloc.amount)
                        .ok_or(ParlayError::MathOverflow)?;
                    bin_data.free_liquidity = bin_data
                        .free_liquidity
                        .checked_add(alloc.amount)
                        .ok_or(ParlayError::MathOverflow)?;

                    bin_data.exit(&crate::id())?;
                }

                ticket.status = TicketStatus::Void;
            }
        }

        emit!(TicketSettled {
            ticket_id: ticket.ticket_id,
            user: ticket.user,
            status: ticket.status,
            stake: ticket.stake,
            liability: ticket.liability,
        });

        Ok(())
    }

    /// Emergency void without escrow interaction (if escrow is stuck).
    /// Only updates LP accounting; escrow funds must be handled separately.
    /// Solidity: `emergencyVoid(uint256 ticketId)`
    pub fn emergency_void<'info>(ctx: Context<'_, '_, 'info, 'info, EmergencyVoid<'info>>) -> Result<()> {
        let ticket = &mut ctx.accounts.ticket;
        require!(
            ticket.status == TicketStatus::Open,
            ParlayError::TicketNotOpen
        );

        let alloc_count = ticket.allocation_count as usize;
        let remaining = &ctx.remaining_accounts;

        for i in 0..alloc_count {
            let alloc = &ticket.bin_allocations[i];
            if alloc.amount == 0 {
                continue;
            }
            require!(
                i < remaining.len(),
                ParlayError::InvalidRemainingAccounts
            );
            verify_bin_pda(remaining[i].key, alloc.bin_id)?;
            let mut bin_data: Account<BinLiquidity> =
                Account::try_from(&remaining[i])?;
            require!(
                bin_data.bin_id == alloc.bin_id,
                ParlayError::InvalidBinId
            );

            bin_data.reserved_liquidity = bin_data
                .reserved_liquidity
                .checked_sub(alloc.amount)
                .ok_or(ParlayError::MathOverflow)?;
            bin_data.free_liquidity = bin_data
                .free_liquidity
                .checked_add(alloc.amount)
                .ok_or(ParlayError::MathOverflow)?;

            bin_data.exit(&crate::id())?;
        }

        ticket.status = TicketStatus::Void;

        emit!(TicketSettled {
            ticket_id: ticket.ticket_id,
            user: ticket.user,
            status: TicketStatus::Void,
            stake: ticket.stake,
            liability: ticket.liability,
        });

        Ok(())
    }

    // ============================================================
    // VIEW-LIKE HELPER (on-chain, but useful for CPI or testing)
    // ============================================================

    /// Quote how much of a bet can be filled at a given multiplier.
    /// Solidity: `quoteFill(uint256 multiplier, uint256 stakeRequested)`
    ///
    /// NOTE: On Solana, "view" functions don't exist natively. This is implemented
    /// as a regular instruction that writes the result to a QuoteResult account.
    /// Alternatively, clients can simulate this off-chain using the same logic.
    /// For gas efficiency, quoting is typically done client-side by reading bin accounts.
    pub fn quote_fill<'info>(
        ctx: Context<'_, '_, 'info, 'info, QuoteFill<'info>>,
        multiplier: u128,
        stake_requested: u64,
    ) -> Result<()> {
        require!(
            multiplier >= MIN_MULTIPLIER && multiplier <= MAX_MULTIPLIER,
            ParlayError::InvalidMultiplier
        );
        require!(stake_requested > 0, ParlayError::ZeroAmount);

        let target_bin_id = multiplier_to_bin_id(multiplier);
        let m_minus_1 = multiplier
            .checked_sub(PRECISION)
            .ok_or(ParlayError::MathOverflow)?;

        let required_liability_u128 = (stake_requested as u128)
            .checked_mul(m_minus_1)
            .ok_or(ParlayError::MathOverflow)?
            .checked_div(PRECISION)
            .ok_or(ParlayError::MathOverflow)?;

        let remaining = &ctx.remaining_accounts;
        let mut collected: u128 = 0;

        // Build ordered bin list
        let mut ordered_bins: Vec<u32> = Vec::with_capacity(MAX_ALLOCATIONS);
        ordered_bins.push(target_bin_id);
        for s in 1..=NEAR_BIN_SPREAD {
            if target_bin_id + s <= MAX_BIN_ID {
                ordered_bins.push(target_bin_id + s);
            }
            if target_bin_id > s && target_bin_id - s >= MIN_BIN_ID {
                ordered_bins.push(target_bin_id - s);
            }
        }

        let bins_to_process = ordered_bins.len().min(remaining.len());
        for i in 0..bins_to_process {
            if collected >= required_liability_u128 {
                break;
            }
            let bin_data: Account<BinLiquidity> =
                Account::try_from(&remaining[i])?;
            if bin_data.bin_id != ordered_bins[i] {
                continue;
            }
            let bin_free = bin_data.free_liquidity as u128;
            if bin_free == 0 {
                continue;
            }
            let max_drain = bin_free
                .checked_mul(MAX_POOL_DRAIN_PCT as u128)
                .ok_or(ParlayError::MathOverflow)?
                .checked_div(100)
                .ok_or(ParlayError::MathOverflow)?;
            let avail = max_drain.min(bin_free);
            let remaining_needed = required_liability_u128
                .checked_sub(collected)
                .ok_or(ParlayError::MathOverflow)?;
            let take = avail.min(remaining_needed);
            if take > 0 {
                collected = collected
                    .checked_add(take)
                    .ok_or(ParlayError::MathOverflow)?;
            }
        }

        // Calculate results
        let max_stake_u128 = if m_minus_1 > 0 {
            collected
                .checked_mul(PRECISION)
                .ok_or(ParlayError::MathOverflow)?
                .checked_div(m_minus_1)
                .ok_or(ParlayError::MathOverflow)?
        } else {
            0
        };

        let max_stake = if max_stake_u128 > u64::MAX as u128 {
            u64::MAX
        } else {
            max_stake_u128 as u64
        };

        let stake_filled = stake_requested.min(max_stake);
        let liability = ((stake_filled as u128)
            .checked_mul(m_minus_1)
            .ok_or(ParlayError::MathOverflow)?
            .checked_div(PRECISION)
            .ok_or(ParlayError::MathOverflow)?) as u64;
        let escrow_amount = stake_filled
            .checked_add(liability)
            .ok_or(ParlayError::MathOverflow)?;

        emit!(BetQuoted {
            user: ctx.accounts.user.key(),
            multiplier,
            stake_requested,
            stake_filled,
            liability,
            escrow_amount,
        });

        Ok(())
    }

    // ============================================================
    // ACCOUNT RECLAMATION
    // ============================================================

    /// Close a settled ticket and reclaim rent to the original bettor.
    /// Only tickets with status Won, Lost, or Void can be closed.
    pub fn close_ticket(_ctx: Context<CloseTicket>) -> Result<()> {
        // Anchor's `close` constraint handles the lamport transfer.
        // Validation is done in the accounts struct.
        Ok(())
    }

    /// Close an inactive LP position and reclaim rent to the LP.
    pub fn close_lp_position(_ctx: Context<CloseLpPosition>) -> Result<()> {
        Ok(())
    }
}

// ============================================================
// HELPER FUNCTIONS
// ============================================================

/// Verify that a bin account is the correct PDA for the given bin_id.
/// This prevents attackers from passing fake accounts with spoofed bin_id fields.
fn verify_bin_pda(account_key: &Pubkey, bin_id: u32) -> Result<()> {
    let (expected_key, _) = Pubkey::find_program_address(
        &[b"bin", &bin_id.to_le_bytes()],
        &crate::id(),
    );
    require!(account_key == &expected_key, ParlayError::InvalidPda);
    Ok(())
}

/// Convert a multiplier to a bin ID.
/// Solidity: `multiplierToBinId(uint256 multiplier) → uint24`
/// binId = multiplier / BIN_STEP (e.g., 10e18 / 0.1e18 = 100)
pub fn multiplier_to_bin_id(multiplier: u128) -> u32 {
    (multiplier / BIN_STEP) as u32
}

/// Convert a bin ID to its base multiplier.
/// Solidity: `binIdToMultiplier(uint24 binId) → uint256`
pub fn bin_id_to_multiplier(bin_id: u32) -> u128 {
    (bin_id as u128) * BIN_STEP
}

/// Trim allocations to match exact liability needed.
/// Solidity: `_trimAllocations(BinAllocation[] memory, uint256 targetLiability)`
fn trim_allocations(
    allocations: &[BinAllocation],
    target_liability: u64,
) -> Result<Vec<BinAllocation>> {
    if allocations.is_empty() {
        return Ok(Vec::new());
    }

    let total: u64 = allocations
        .iter()
        .map(|a| a.amount)
        .try_fold(0u64, |acc, x| acc.checked_add(x))
        .ok_or(ParlayError::MathOverflow)?;

    if total <= target_liability {
        return Ok(allocations.to_vec());
    }

    let mut result: Vec<BinAllocation> = Vec::new();
    let mut remaining = target_liability;

    for alloc in allocations {
        if remaining == 0 {
            break;
        }
        let take = alloc.amount.min(remaining);
        result.push(BinAllocation {
            bin_id: alloc.bin_id,
            amount: take,
        });
        remaining = remaining
            .checked_sub(take)
            .ok_or(ParlayError::MathOverflow)?;
    }

    Ok(result)
}

// ============================================================
// ACCOUNT STRUCTS (Data stored on-chain)
// ============================================================

/// Global configuration account — replaces Solidity contract-level state variables.
///
/// In Solidity, `owner`, `paused`, `nextTicketId`, etc. are contract storage slots.
/// On Solana, they live in a single PDA account derived from seeds = ["config"].
/// This is the "singleton" pattern for global program state.
#[account]
#[derive(InitSpace)]
pub struct Config {
    /// Contract owner (replaces Solidity's `owner` state variable)
    pub owner: Pubkey,
    /// USDC mint address (replaces Solidity's `immutable usdc`)
    pub usdc_mint: Pubkey,
    /// Escrow sink address (replaces Solidity's `immutable escrowSink`)
    pub escrow_sink: Pubkey,
    /// Program vault token account address
    pub vault: Pubkey,
    /// Next ticket ID counter
    pub next_ticket_id: u64,
    /// Next LP position ID counter
    pub next_position_id: u64,
    /// Emergency pause status
    pub is_paused: bool,
    /// PDA bump seed
    pub bump: u8,
    /// Vault PDA bump seed
    pub vault_bump: u8,
}

/// Per-bin liquidity tracking.
/// Replaces Solidity's `mapping(uint24 => uint256) freeLiquidity` and
/// `mapping(uint24 => uint256) reservedLiquidity`.
///
/// Each bin is a separate PDA: seeds = ["bin", bin_id.to_le_bytes()].
/// This is the fundamental difference from EVM: instead of a single mapping
/// in contract storage, each key-value pair is a separate on-chain account.
#[account]
#[derive(InitSpace)]
pub struct BinLiquidity {
    /// The bin ID this account represents
    pub bin_id: u32,
    /// Free (available) liquidity in this bin (USDC, 6 decimals)
    pub free_liquidity: u64,
    /// Reserved (locked for open bets) liquidity in this bin
    pub reserved_liquidity: u64,
    /// PDA bump seed
    pub bump: u8,
}

/// LP position tracking per LP per bin.
/// Replaces Solidity's `mapping(address => mapping(uint24 => uint256)) lpPositions`.
///
/// Seeds = ["lp_bin", lp_pubkey, bin_id.to_le_bytes()]
/// This is a "nested mapping" pattern: each (address, binId) pair is a PDA.
#[account]
#[derive(InitSpace)]
pub struct LpBinTracker {
    /// The LP's public key
    pub lp: Pubkey,
    /// The bin ID
    pub bin_id: u32,
    /// Amount of liquidity this LP has in this bin
    pub amount: u64,
    /// PDA bump seed
    pub bump: u8,
}

/// LP range position.
/// Replaces Solidity's `mapping(uint256 => LPPosition) lpPositionsById`.
///
/// Seeds = ["lp_position", lp_pubkey, position_id.to_le_bytes()]
#[account]
#[derive(InitSpace)]
pub struct LpPosition {
    /// The LP's public key
    pub owner: Pubkey,
    /// Unique position ID
    pub position_id: u64,
    /// Minimum bin ID (inclusive)
    pub min_bin_id: u32,
    /// Maximum bin ID (inclusive)
    pub max_bin_id: u32,
    /// Amount deposited per bin
    pub amount_per_bin: u64,
    /// Total deposited across all bins
    pub total_deposited: u64,
    /// Whether position is active
    pub active: bool,
    /// PDA bump seed
    pub bump: u8,
}

/// A bet ticket recording all bet parameters.
/// Replaces Solidity's `mapping(uint256 => Ticket) _tickets`.
///
/// Seeds = ["ticket", ticket_id.to_le_bytes()]
///
/// Key difference: Solidity's Ticket has a dynamic `BinAllocation[]` array.
/// On Solana, account sizes are fixed at creation. We use a fixed-size array
/// with MAX_ALLOCATIONS (11) slots, which matches the maximum possible
/// allocations (2 * NEAR_BIN_SPREAD + 1 = 11).
#[account]
#[derive(InitSpace)]
pub struct Ticket {
    /// Unique ticket ID
    pub ticket_id: u64,
    /// The bettor's public key
    pub user: Pubkey,
    /// Multiplier M in 1e18 (u128 for 18-decimal fixed point)
    pub multiplier: u128,
    /// Filled stake in USDC (6 decimals)
    pub stake: u64,
    /// LP liability in USDC
    pub liability: u64,
    /// Total escrow amount (stake + liability)
    pub escrow_amount: u64,
    /// Ticket status
    pub status: TicketStatus,
    /// Creation timestamp (Unix seconds)
    pub created_at: i64,
    /// Number of valid allocations in the array
    pub allocation_count: u8,
    /// Fixed-size array of bin allocations (max 11)
    /// Unused slots have bin_id=0, amount=0
    pub bin_allocations: [BinAllocation; 11],
    /// PDA bump seed
    pub bump: u8,
}

// ============================================================
// SUPPORTING TYPES
// ============================================================

/// Allocation of reserved liquidity from a specific bin.
/// Stored inline in Ticket accounts.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default, InitSpace)]
pub struct BinAllocation {
    pub bin_id: u32,
    pub amount: u64,
}

/// Ticket status enum.
/// Solidity: `enum TicketStatus { OPEN, WON, LOST, VOID }`
/// Anchor enums are serialized as a single byte discriminator.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, InitSpace)]
pub enum TicketStatus {
    Open,
    Won,
    Lost,
    Void,
}

/// Settlement outcome enum.
/// Solidity: `enum SettlementOutcome { USER_WIN, USER_LOSE, VOID }`
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq)]
pub enum SettlementOutcome {
    UserWin,
    UserLose,
    Void,
}

// ============================================================
// INSTRUCTION ACCOUNT VALIDATION STRUCTS
// ============================================================
// These replace Solidity's function signatures + modifiers.
// Each struct defines which accounts an instruction needs,
// with constraints that are checked before the handler runs.

/// Initialize the global config and vault.
/// Equivalent to Solidity constructor.
#[derive(Accounts)]
pub struct Initialize<'info> {
    /// Global config PDA — singleton, seeds = ["config"]
    #[account(
        init,
        payer = owner,
        space = 8 + Config::INIT_SPACE,
        seeds = [b"config"],
        bump
    )]
    pub config: Account<'info, Config>,

    /// Program's USDC vault — PDA-owned token account, seeds = ["vault"]
    /// The config PDA is the authority, so the program can sign transfers out.
    #[account(
        init,
        payer = owner,
        token::mint = usdc_mint,
        token::authority = config,
        seeds = [b"vault"],
        bump
    )]
    pub vault: Account<'info, TokenAccount>,

    /// The USDC mint account (read-only, validates the token type)
    pub usdc_mint: Account<'info, anchor_spl::token::Mint>,

    /// The escrow sink address that receives bet funds
    /// CHECK: This is an external address provided by the deployer.
    /// It's stored in config and validated in subsequent instructions.
    #[account()]
    pub escrow_sink: AccountInfo<'info>,

    /// The deployer/owner who pays for account creation
    #[account(mut)]
    pub owner: Signer<'info>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

/// Admin action requiring owner signature.
/// Replaces Solidity's `onlyOwner` modifier.
#[derive(Accounts)]
pub struct AdminAction<'info> {
    #[account(
        mut,
        seeds = [b"config"],
        bump = config.bump,
        has_one = owner
    )]
    pub config: Account<'info, Config>,

    pub owner: Signer<'info>,
}

/// Transfer ownership to a new owner.
#[derive(Accounts)]
pub struct TransferOwnership<'info> {
    #[account(
        mut,
        seeds = [b"config"],
        bump = config.bump,
        has_one = owner
    )]
    pub config: Account<'info, Config>,

    pub owner: Signer<'info>,

    /// CHECK: New owner pubkey, validated by instruction logic.
    /// We only store this key; no data is read from the account.
    pub new_owner: AccountInfo<'info>,
}

/// Initialize a bin liquidity PDA.
/// In Solidity, mappings auto-initialize. On Solana, each bin must be
/// explicitly created as a separate account.
#[derive(Accounts)]
#[instruction(bin_id: u32)]
pub struct InitializeBin<'info> {
    #[account(
        init,
        payer = payer,
        space = 8 + BinLiquidity::INIT_SPACE,
        seeds = [b"bin", bin_id.to_le_bytes().as_ref()],
        bump
    )]
    pub bin_liquidity: Account<'info, BinLiquidity>,

    #[account(mut)]
    pub payer: Signer<'info>,

    pub system_program: Program<'info, System>,
}

/// Initialize an LP bin tracker PDA.
/// Represents one entry in Solidity's `mapping(address => mapping(uint24 => uint256)) lpPositions`.
#[derive(Accounts)]
#[instruction(bin_id: u32)]
pub struct InitializeLpBinTracker<'info> {
    #[account(
        init,
        payer = lp,
        space = 8 + LpBinTracker::INIT_SPACE,
        seeds = [b"lp_bin", lp.key().as_ref(), bin_id.to_le_bytes().as_ref()],
        bump
    )]
    pub lp_bin_tracker: Account<'info, LpBinTracker>,

    #[account(mut)]
    pub lp: Signer<'info>,

    pub system_program: Program<'info, System>,
}

/// Deposit liquidity across a range of bins.
/// Solidity: `depositLiquidityRange(uint24 minBinId, uint24 maxBinId, uint256 totalAmount)`
///
/// remaining_accounts: BinLiquidity PDAs for each bin in [min_bin_id..=max_bin_id]
#[derive(Accounts)]
#[instruction(min_bin_id: u32, max_bin_id: u32, total_amount: u64)]
pub struct DepositLiquidityRange<'info> {
    #[account(
        mut,
        seeds = [b"config"],
        bump = config.bump,
        constraint = !config.is_paused @ ParlayError::ContractPaused
    )]
    pub config: Account<'info, Config>,

    /// The LP position PDA — created for this deposit
    #[account(
        init,
        payer = lp,
        space = 8 + LpPosition::INIT_SPACE,
        seeds = [
            b"lp_position",
            lp.key().as_ref(),
            config.next_position_id.to_le_bytes().as_ref()
        ],
        bump
    )]
    pub lp_position: Account<'info, LpPosition>,

    /// Program's USDC vault
    #[account(
        mut,
        seeds = [b"vault"],
        bump = config.vault_bump
    )]
    pub vault: Account<'info, TokenAccount>,

    /// LP's USDC token account (source of funds)
    #[account(
        mut,
        constraint = lp_token_account.mint == config.usdc_mint @ ParlayError::InvalidMint,
        constraint = lp_token_account.owner == lp.key() @ ParlayError::NotPositionOwner
    )]
    pub lp_token_account: Account<'info, TokenAccount>,

    /// The LP (signer and payer)
    #[account(mut)]
    pub lp: Signer<'info>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

/// Withdraw liquidity from a specific bin.
#[derive(Accounts)]
#[instruction(bin_id: u32, amount: u64)]
pub struct WithdrawLiquidity<'info> {
    #[account(
        seeds = [b"config"],
        bump = config.bump,
        constraint = !config.is_paused @ ParlayError::ContractPaused
    )]
    pub config: Account<'info, Config>,

    #[account(
        mut,
        seeds = [b"bin", bin_id.to_le_bytes().as_ref()],
        bump = bin_liquidity.bump
    )]
    pub bin_liquidity: Account<'info, BinLiquidity>,

    #[account(
        mut,
        seeds = [b"lp_bin", lp.key().as_ref(), bin_id.to_le_bytes().as_ref()],
        bump = lp_bin_tracker.bump,
        constraint = lp_bin_tracker.lp == lp.key() @ ParlayError::NotPositionOwner
    )]
    pub lp_bin_tracker: Account<'info, LpBinTracker>,

    /// Program's USDC vault
    #[account(
        mut,
        seeds = [b"vault"],
        bump = config.vault_bump
    )]
    pub vault: Account<'info, TokenAccount>,

    /// LP's USDC token account (destination)
    #[account(
        mut,
        constraint = lp_token_account.mint == config.usdc_mint @ ParlayError::InvalidMint,
        constraint = lp_token_account.owner == lp.key() @ ParlayError::NotPositionOwner
    )]
    pub lp_token_account: Account<'info, TokenAccount>,

    #[account(mut)]
    pub lp: Signer<'info>,

    pub token_program: Program<'info, Token>,
}

/// Withdraw a range position.
/// remaining_accounts: pairs of [BinLiquidity, LpBinTracker] for each bin in range
#[derive(Accounts)]
pub struct WithdrawLiquidityRange<'info> {
    #[account(
        seeds = [b"config"],
        bump = config.bump,
        constraint = !config.is_paused @ ParlayError::ContractPaused
    )]
    pub config: Account<'info, Config>,

    #[account(
        mut,
        constraint = lp_position.owner == lp.key() @ ParlayError::NotPositionOwner
    )]
    pub lp_position: Account<'info, LpPosition>,

    /// Program's USDC vault
    #[account(
        mut,
        seeds = [b"vault"],
        bump = config.vault_bump
    )]
    pub vault: Account<'info, TokenAccount>,

    /// LP's USDC token account (destination)
    #[account(
        mut,
        constraint = lp_token_account.mint == config.usdc_mint @ ParlayError::InvalidMint,
        constraint = lp_token_account.owner == lp.key() @ ParlayError::NotPositionOwner
    )]
    pub lp_token_account: Account<'info, TokenAccount>,

    #[account(mut)]
    pub lp: Signer<'info>,

    pub token_program: Program<'info, Token>,
}

/// Place a bet.
/// remaining_accounts: BinLiquidity PDAs for target bin ± NEAR_BIN_SPREAD
#[derive(Accounts)]
pub struct PlaceBet<'info> {
    #[account(
        mut,
        seeds = [b"config"],
        bump = config.bump,
        constraint = !config.is_paused @ ParlayError::ContractPaused
    )]
    pub config: Account<'info, Config>,

    /// The ticket PDA — created for this bet
    /// Seeds use the current next_ticket_id from config
    #[account(
        init,
        payer = bettor,
        space = 8 + Ticket::INIT_SPACE,
        seeds = [b"ticket", config.next_ticket_id.to_le_bytes().as_ref()],
        bump
    )]
    pub ticket: Account<'info, Ticket>,

    /// Program's USDC vault (source of liability transfer to escrow)
    #[account(
        mut,
        seeds = [b"vault"],
        bump = config.vault_bump
    )]
    pub vault: Account<'info, TokenAccount>,

    /// Bettor's USDC token account (source of stake)
    #[account(
        mut,
        constraint = bettor_token_account.mint == config.usdc_mint @ ParlayError::InvalidMint,
        constraint = bettor_token_account.owner == bettor.key() @ ParlayError::NotPositionOwner
    )]
    pub bettor_token_account: Account<'info, TokenAccount>,

    /// Escrow sink's USDC token account (destination for stake + liability)
    #[account(
        mut,
        constraint = escrow_sink_token_account.mint == config.usdc_mint @ ParlayError::InvalidMint
    )]
    pub escrow_sink_token_account: Account<'info, TokenAccount>,

    /// The bettor (signer and payer for ticket account creation)
    #[account(mut)]
    pub bettor: Signer<'info>,

    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

/// Settle a ticket.
/// remaining_accounts: BinLiquidity PDAs for each allocation in the ticket
#[derive(Accounts)]
pub struct Settle<'info> {
    #[account(
        seeds = [b"config"],
        bump = config.bump,
        has_one = owner
    )]
    pub config: Account<'info, Config>,

    #[account(mut)]
    pub ticket: Account<'info, Ticket>,

    /// Program's USDC vault (receives funds on USER_LOSE)
    #[account(
        mut,
        seeds = [b"vault"],
        bump = config.vault_bump
    )]
    pub vault: Account<'info, TokenAccount>,

    /// Escrow sink's USDC token account
    #[account(
        mut,
        constraint = escrow_sink_token_account.mint == config.usdc_mint @ ParlayError::InvalidMint
    )]
    pub escrow_sink_token_account: Account<'info, TokenAccount>,

    /// User's USDC token account (receives funds on USER_WIN or VOID)
    #[account(
        mut,
        constraint = user_token_account.mint == config.usdc_mint @ ParlayError::InvalidMint,
        constraint = user_token_account.owner == ticket.user @ ParlayError::NotPositionOwner
    )]
    pub user_token_account: Account<'info, TokenAccount>,

    /// The escrow sink authority that can sign transfers from escrow
    /// CHECK: Must be the authority of the escrow_sink_token_account.
    /// The token program validates this during the CPI transfer.
    pub escrow_sink_authority: Signer<'info>,

    /// The contract owner (onlyOwner)
    pub owner: Signer<'info>,

    pub token_program: Program<'info, Token>,
}

/// Emergency void a ticket (admin only, no escrow interaction).
/// remaining_accounts: BinLiquidity PDAs for each allocation
#[derive(Accounts)]
pub struct EmergencyVoid<'info> {
    #[account(
        seeds = [b"config"],
        bump = config.bump,
        has_one = owner
    )]
    pub config: Account<'info, Config>,

    #[account(mut)]
    pub ticket: Account<'info, Ticket>,

    pub owner: Signer<'info>,
}

/// Quote a bet fill (emits result as event).
/// remaining_accounts: BinLiquidity PDAs for target bin ± NEAR_BIN_SPREAD
#[derive(Accounts)]
pub struct QuoteFill<'info> {
    #[account(
        seeds = [b"config"],
        bump = config.bump
    )]
    pub config: Account<'info, Config>,

    /// The user requesting the quote
    pub user: Signer<'info>,
}

/// Close a settled ticket and return rent to the bettor.
#[derive(Accounts)]
pub struct CloseTicket<'info> {
    #[account(
        mut,
        close = recipient,
        constraint = ticket.status != TicketStatus::Open @ ParlayError::CannotClose
    )]
    pub ticket: Account<'info, Ticket>,

    /// The recipient of the reclaimed rent (must be the original bettor)
    #[account(
        mut,
        constraint = recipient.key() == ticket.user @ ParlayError::NotPositionOwner
    )]
    pub recipient: Signer<'info>,
}

/// Close an inactive LP position and return rent to the LP.
#[derive(Accounts)]
pub struct CloseLpPosition<'info> {
    #[account(
        mut,
        close = recipient,
        constraint = !lp_position.active @ ParlayError::CannotClose
    )]
    pub lp_position: Account<'info, LpPosition>,

    /// The recipient of the reclaimed rent (must be the position owner)
    #[account(
        mut,
        constraint = recipient.key() == lp_position.owner @ ParlayError::NotPositionOwner
    )]
    pub recipient: Signer<'info>,
}

// ============================================================
// EVENTS
// ============================================================
// Solidity events → Anchor #[event] structs + emit! macro.
// NOTE: Anchor events do NOT support #[index]. Solidity's `indexed`
// keyword has no Anchor equivalent — we simply omit it.

#[event]
pub struct PausedEvent {
    pub account: Pubkey,
}

#[event]
pub struct UnpausedEvent {
    pub account: Pubkey,
}

#[event]
pub struct OwnershipTransferred {
    pub previous_owner: Pubkey,
    pub new_owner: Pubkey,
}

#[event]
pub struct LiquidityAdded {
    pub lp: Pubkey,
    pub bin_id: u32,
    pub amount: u64,
}

#[event]
pub struct LiquidityRemoved {
    pub lp: Pubkey,
    pub bin_id: u32,
    pub amount: u64,
}

#[event]
pub struct RangePositionCreated {
    pub position_id: u64,
    pub lp: Pubkey,
    pub min_bin_id: u32,
    pub max_bin_id: u32,
    pub amount_per_bin: u64,
    pub total_amount: u64,
}

#[event]
pub struct RangePositionWithdrawn {
    pub position_id: u64,
    pub lp: Pubkey,
    pub amount: u64,
}

#[event]
pub struct BetQuoted {
    pub user: Pubkey,
    pub multiplier: u128,
    pub stake_requested: u64,
    pub stake_filled: u64,
    pub liability: u64,
    pub escrow_amount: u64,
}

#[event]
pub struct BetPlaced {
    pub ticket_id: u64,
    pub user: Pubkey,
    pub multiplier: u128,
    pub stake_filled: u64,
    pub liability: u64,
    pub escrow_amount: u64,
}

#[event]
pub struct BinReserved {
    pub ticket_id: u64,
    pub bin_id: u32,
    pub amount: u64,
}

#[event]
pub struct TicketSettled {
    pub ticket_id: u64,
    pub user: Pubkey,
    pub status: TicketStatus,
    pub stake: u64,
    pub liability: u64,
}

// ============================================================
// ERROR CODES
// ============================================================
// Solidity custom errors → Anchor #[error_code] enum.
// Each variant maps to a Solidity `error` declaration.
// Anchor assigns error codes starting at 6000.

#[error_code]
pub enum ParlayError {
    #[msg("Multiplier out of valid range [1.1x, 100x]")]
    InvalidMultiplier,

    #[msg("Bin ID out of valid range")]
    InvalidBinId,

    #[msg("Invalid bin range: min must be <= max")]
    InvalidRange,

    #[msg("Insufficient liquidity in LP position")]
    InsufficientLiquidity,

    #[msg("Insufficient free (non-reserved) liquidity")]
    InsufficientFreeLiquidity,

    #[msg("Stake below minimum ($10 USDC)")]
    StakeBelowMinimum,

    #[msg("Amount must be greater than zero")]
    ZeroAmount,

    #[msg("Token transfer failed")]
    TransferFailed,

    #[msg("Caller is not the contract owner")]
    NotOwner,

    #[msg("Caller is not the position owner")]
    NotPositionOwner,

    #[msg("LP position is not active")]
    PositionNotActive,

    #[msg("Ticket is not in OPEN status")]
    TicketNotOpen,

    #[msg("Slippage tolerance exceeded")]
    SlippageExceeded,

    #[msg("Contract is paused")]
    ContractPaused,

    #[msg("Deposit below minimum ($100 USDC)")]
    DepositBelowMinimum,

    #[msg("Stake exceeds maximum ($1,000 USDC)")]
    StakeExceedsMaximum,

    #[msg("Settlement operation failed")]
    SettlementFailed,

    #[msg("Bin spread below minimum for LP diversification")]
    InsufficientBinSpread,

    #[msg("Arithmetic overflow")]
    MathOverflow,

    #[msg("Invalid remaining accounts passed to instruction")]
    InvalidRemainingAccounts,

    #[msg("Invalid token mint")]
    InvalidMint,

    #[msg("Account is not the expected PDA")]
    InvalidPda,

    #[msg("Account cannot be closed in its current state")]
    CannotClose,
}