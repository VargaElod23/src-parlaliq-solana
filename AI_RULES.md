# AI Translation Rules and Context

## Overview
This document contains the enriched context and guidelines for translating from SOLIDITY to Solana (Anchor).
Generated on: 2026-02-11

---

## 🎯 Target Ecosystem: Solana (Anchor)

### Current Version
**0.32.1**

### Latest Release Notes
# Latest Releases

## ANCHOR - v0.32.1

**Published:** 10/10/2025
**Release URL:** https://github.com/solana-foundation/anchor/releases/tag/v0.32.1

### Full Release Notes
The 0.32.1 patch release is here. This patch is aimed to fix the `anchor deploy` race condition found in `0.32.0`.

Check out the release notes from [Anchor website](https://www.anchor-lang.com/docs/updates/release-notes/0-32-1) or [GitHub](https://github.com/solana-foundation/anchor/blob/v0.32.1/docs/src/pages/release-notes/0.32.1.md).

For a list of notable changes with their associated PRs, see the [CHANGELOG](https://github.com/solana-foundation/anchor/blob/v0.32.1/CHANGELOG.md#0320).

### Documentation
- https://www.anchor-lang.com/docs/updates/release-notes/0-32-1
- https://github.com/solana-foundation/anchor/blob/v0.32.1/docs/src/pages/release-notes/0.32.1.md


---
Fetched: 2026-02-11T13:40:59.714Z

### Official Documentation
- https://github.com/solana-foundation/anchor/releases/tag/v0.32.1
- https://www.anchor-lang.com/docs/updates/release-notes/0-32-1
- https://github.com/solana-foundation/anchor/blob/v0.32.1/docs/src/pages/release-notes/0.32.1.md
- https://github.com/solana-foundation/anchor/blob/v0.32.1/CHANGELOG.md#0320
- https://www.anchor-lang.com/docs/updates/release-notes/0-32-1
- https://github.com/solana-foundation/anchor/blob/v0.32.1/docs/src/pages/release-notes/0.32.1.md


---

## 📚 Ecosystem Documentation Summary

**Total Documentation Size:** 8KB

### Key Documentation Highlights
# Solana LLM-Optimized Documentation

# Solana

> Solana is the high-performance blockchain designed for mass adoption, capable of processing thousands of transactions per second with sub-second finality.

This documentation provides comprehensive guides, references, and tutorials for developers building on Solana.

## AI Agent Resources

- [SKILL.md](https://solana.com/SKILL.md): Comprehensive guide for AI agents to understand and build on Solana
- [Full Documentation](https://solana.com/llms-full.txt): Complete inline documentation with code examples and API reference

## Core Concepts

- [Accounts](https://solana.com/docs/core/accounts): How Solana stores data in accounts
- [Transactions](https://solana.com/docs/core/transactions): The fundamental building blocks for interacting with Solana
- [Programs](https://solana.com/docs/core/programs): Smart contracts on Solana
- [Program Derived Addresses](https://solana.com/docs/core/pda): Deterministic addresses for program-controlled accounts
- [Cross Program Invocation](https://solana.com/docs/core/cpi): How programs invoke other programs
- [Fees on Solana](https://solana.com/docs/core/fees): Transaction costs and priority fees

## Getting Started

- [Introduction](https://solana.com/docs/intro): Overview of Solana development
- [Quick Start](https://solana.com/docs/intro/quick-start): Build your first Solana program
- [Installation](https://solana.com/docs/intro/installation): Set up your local development environment

## Tokens

- [Token Basics](https://solana.com/docs/tokens/basics): SPL Token fundamentals
- [Create Mint](https://solana.com/docs/tokens/basics/create-mint): Create new token mints
- [Token Extensions](https://solana.com/docs/tokens/extensions): Token-2022 program features

## Frontend

- [@solana/client](https://solana.com/docs/frontend/client): Headless client runtime for Solana frontends
- [@solana/react-hooks](https://solana.com/docs/frontend/react-hooks): React hooks and provider for Solana apps


[... Full 8KB documentation available in context ...]

---

## 🔄 Translation Guide

# Solidity → Solana/Anchor Translation Guide

## Core Differences

### 1. Account Model vs Contract Storage
**Solidity:** Contract stores all data
**Solana:** Data stored in separate PDA accounts

```rust
#[account]
pub struct UserData {
    pub owner: Pubkey,
    pub balance: u64,
    pub bump: u8,
}
```

### 2. Program Derived Addresses (PDAs)
```rust
#[derive(Accounts)]
pub struct Initialize<'info> {
    #[account(
        init,
        payer = user,
        space = 8 + UserData::LEN,
        seeds = [b"user-data", user.key().as_ref()],
        bump
    )]
    pub user_data: Account<'info, UserData>,

    #[account(mut)]
    pub user: Signer<'info>,

    pub system_program: Program<'info, System>,
}
```

### 3. Instructions vs Functions
**Solidity:** public functions
**Anchor:** instruction handlers

```rust
pub fn transfer(ctx: Context<Transfer>, amount: u64) -> Result<()> {
    let from = &mut ctx.accounts.from;
    let to = &mut ctx.accounts.to;

    require!(from.balance >= amount, ErrorCode::InsufficientFunds);

    from.balance = from.balance.checked_sub(amount).unwrap();
    to.balance = to.balance.checked_add(amount).unwrap();

    Ok(())
}
```

### 4. Security Constraints
```rust
#[account(
    mut,
    has_one = authority,  // Verify authority matches
    constraint = account.balance >= amount @ ErrorCode::InsufficientFunds
)]
pub account: Account<'info, TokenAccount>,
```

## Best Practices
1. Always use checked arithmetic
2. Implement proper PDA validation
3. Use anchor constraints for security
4. Close accounts when done to reclaim SOL


---

## 🗺️ Feature Compatibility Matrix

### Mapping
# mapping → SOLANA

Use PDA accounts with seeds based on keys. Each entry is a separate account.

💡 Use get-translation-guide({ from: 'solidity', to: 'solana' }) for complete examples.

### Modifier
# modifier → SOLANA

Use Anchor constraints like has_one, constraint, or custom validation in instruction

💡 Use get-translation-guide({ from: 'solidity', to: 'solana' }) for complete examples.

### Event
# event → SOLANA

Use anchor_lang::emit! macro with event structs

💡 Use get-translation-guide({ from: 'solidity', to: 'solana' }) for complete examples.

### Inheritance
# inheritance → SOLANA

No inheritance. Use traits and composition patterns

💡 Use get-translation-guide({ from: 'solidity', to: 'solana' }) for complete examples.

### Payable
# payable → SOLANA

Transfer SOL using system_program instructions or use SPL tokens

💡 Use get-translation-guide({ from: 'solidity', to: 'solana' }) for complete examples.

### Constructor
# constructor → SOLANA

Use initialize instruction with PDA account creation

💡 Use get-translation-guide({ from: 'solidity', to: 'solana' }) for complete examples.


---

## ✅ Translation Checklist

When translating, ensure you:

1. **Use Current Syntax**
   - Follow version 0.32.1 conventions
   - Reference the latest release notes for breaking changes
   - Use modern, idiomatic patterns

2. **Apply Feature Mappings**
   - Map each Solidity feature using the compatibility matrix above
   - Document any features that don't have direct equivalents
   - Provide workarounds for unsupported patterns

3. **Follow Best Practices**
   - Use ecosystem-specific naming conventions
   - Implement proper error handling
   - Add security best practices
   - Include comprehensive inline comments

4. **Test Compatibility**
   - Ensure code compiles with current toolchain
   - Verify all dependencies are available
   - Check for deprecated APIs or patterns

5. **Preserve Functionality**
   - Maintain the original contract's behavior
   - Document any behavioral differences
   - Ensure equivalent security guarantees

---

## 📝 Notes

- This context was generated dynamically from official sources
- Documentation is current as of 2026-02-11
- Review and update this file if translating to a different version
- Consult official docs for detailed API references

---

## 🔗 Resources

- https://github.com/solana-foundation/anchor/releases/tag/v0.32.1
- https://www.anchor-lang.com/docs/updates/release-notes/0-32-1
- https://github.com/solana-foundation/anchor/blob/v0.32.1/docs/src/pages/release-notes/0.32.1.md
- https://github.com/solana-foundation/anchor/blob/v0.32.1/CHANGELOG.md#0320
- https://www.anchor-lang.com/docs/updates/release-notes/0-32-1
- https://github.com/solana-foundation/anchor/blob/v0.32.1/docs/src/pages/release-notes/0.32.1.md

---

*Generated by Dyad Translation Pipeline v1.0*
*Context enriched with 8KB of live documentation*
