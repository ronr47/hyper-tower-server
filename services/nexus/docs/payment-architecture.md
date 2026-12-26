# Nexus Automator — Payment Architecture

## Non-Negotiable Rules
- Currency defaults to **PGK** and is verified on every transaction.
- Uploaded screenshots and customer-supplied reference strings are **never** accepted as proof of settlement.
- Every state transition is appended to an immutable JSONL event ledger with SHA-256 hash chaining.
- Duplicate `transaction_ref` values are rejected/treated idempotently.
- Provider API endpoints and webhook secrets must come from official Kina Bank / BSP merchant onboarding documentation.
