---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
region: src/billing
---
## Context

Floating-point rounding caused invoice mismatches across currencies.

## Decision

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E · decision
> Billing stores all monetary amounts as integer minor units.

## Consequences

Every price field uses integer cents and converts only during display formatting.
