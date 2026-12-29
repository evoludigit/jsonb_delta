# Threat Model

**Version**: 1.1
**Last Updated**: 2025-12-13
**Next Review**: 2026-03-13

## Overview

This document describes the security threat model for jsonb_delta using the **STRIDE** framework (Microsoft threat modeling methodology).

## Attack Surface

### 1. SQL Injection via JSONB Manipulation

**Threat Categories**: Spoofing, Tampering

**Attack Vector**:
- Attacker provides malicious JSONB path strings
- Attacker provides malicious JSON documents

**Mitigations**:
- ✅ Type-safe pgrx bindings (no string concatenation)
- ✅ All parameters use PostgreSQL's type system
- ✅ serde_json handles all JSON parsing safely

**Residual Risk**: **LOW**

**Testing**: SQL injection test suite in `test/sql/`

---

### 2. Denial of Service (DoS)

#### 2a. Complex JSONB Documents

**Threat Category**: Denial of Service

**Attack Vectors**:
- Deeply nested JSON (10,000+ levels)
- Extremely large JSON documents (100MB+)
- Cyclic references (JSON doesn't support, but validate)

**Mitigations**:
- ✅ PostgreSQL memory limits (work_mem, max_stack_depth)
- ✅ O(n) time complexity algorithms
- ✅ No unbounded recursion
- ✅ **Explicit depth limit: MAX 1000 levels** where a function recurses, and max 1000 path segments
- ✅ `statement_timeout` stops every function that walks a document (`src/resource_limits.rs`)
- ✅ Per-call limits on array padding and on copies of one value
- ✅ Clear error messages for violations

**Residual Risk**: **LOW** → Depth limits implemented

**DREAD Score (Before)**: 35/50
- Damage: 8 (service disruption)
- Reproducibility: 7 (easy to reproduce)
- Exploitability: 5 (requires knowledge)
- Affected Users: 8 (all users)
- Discoverability: 7 (obvious attack vector)

**DREAD Score (After)**: 21/50
- Damage: 3 (graceful error, no crash)
- Reproducibility: 7 (still easy to attempt)
- Exploitability: 3 (blocked at 1000 levels)
- Affected Users: 3 (attacker gets error)
- Discoverability: 5 (documented limit)

---

#### 2b. Algorithmic Complexity Attacks

**Threat Category**: Denial of Service

**Attack Vector**:
- Trigger worst-case O(n²) behavior
- Exploit unoptimized array operations

**Mitigations**:
- ✅ Performance benchmarks validate efficiency

**Residual Risk**: batch updates compare every element with every update, so large batches are
expensive.

**Testing**: Benchmark suite in `test/benchmark_*.sql`

---

### 3. Memory Safety Vulnerabilities

**Threat Categories**: Tampering, Elevation of Privilege

**Attack Vectors**:
- Buffer overflow in unsafe code
- Use-after-free in pgrx bindings
- Data races in concurrent operations

**Mitigations**:
- ✅ Rust memory safety (compile-time guarantees)
- ✅ `unsafe` confined to three files, listed in `src/binary/mod.rs`; the compiler forbids it in the exported functions
- ✅ Test suite runs on servers built with assertions and memory-context checks

**Residual Risk**: **LOW**

**Testing**:
- `cargo pgrx test` on PostgreSQL 15-19 for every PR
- MIRI and sanitizers do not run in CI

---

### 4. Dependency Vulnerabilities

**Threat Category**: Elevation of Privilege

**Attack Vector**:
- Exploit vulnerable serde_json version
- Exploit vulnerable pgrx version
- Supply chain attack (malicious dependency)

**Mitigations**:
- ✅ Minimal dependencies (only 3 runtime crates)
- ✅ cargo deny on every PR
- ✅ Locked dependencies (Cargo.lock committed)
- ✅ SBOM generation for transparency

**Residual Risk**: **LOW**

**Testing**: cargo deny on every PR and push

---

### 5. Privilege Escalation

**Threat Category**: Elevation of Privilege

**Attack Vector**:
- Exploit PostgreSQL permission bypass
- Exploit unsafe code to gain shell access
- SQL injection to access unauthorized data

**Mitigations**:
- ✅ PostgreSQL GRANT/REVOKE enforced
- ✅ Functions run with caller's privileges (SECURITY DEFINER not used)
- ✅ No system calls (no shell access)
- ✅ No file I/O operations

**Residual Risk**: **LOW**

**Best Practice**: Users should apply least-privilege principle:

```sql
GRANT EXECUTE ON FUNCTION jsonb_merge_shallow(jsonb, jsonb) TO app_user;
REVOKE ALL ON TABLE source_table FROM app_user;
```

---

### 6. Data Corruption

**Threat Categories**: Tampering, Repudiation

**Attack Vectors**:
- Race condition in concurrent JSONB updates
- Incorrect merge logic corrupts data
- Type confusion leads to invalid JSONB

**Mitigations**:
- ✅ PostgreSQL MVCC (Multi-Version Concurrency Control)
- ✅ Atomic operations (no partial updates)
- ✅ Input validation (type checking)
- ✅ Comprehensive test suite (654 LOC SQL tests)

**Known issue in 0.4.1 and earlier**: `jsonb_apply_changeset` can alter large or high-precision
numbers, and non-ASCII text in databases that do not use UTF-8. Later versions keep numbers exact and refuse databases that do not
use UTF-8. See
[#52](https://github.com/evoludigit/jsonb_delta/issues/52).

**Testing**:
- Generated documents compared with native SQL (`src/sql_properties.rs`)
- Differential tests against a safe-Rust reference implementation
- SQL integration tests in `test/sql/`

---

### 7. Information Disclosure

**Threat Category**: Information Disclosure

**Attack Vector**:
- Error messages leak sensitive data
- Debug logs expose internal state

**Mitigations**:
- ✅ Generic error messages (no data leakage)
- ✅ No debug logging in production
- ✅ PostgreSQL controls query visibility (pg_stat_statements)

**Residual Risk**: **LOW**

---

## DREAD Risk Scoring

| Threat | Damage | Reproducibility | Exploitability | Affected Users | Discoverability | **Total** | Priority |
|--------|--------|-----------------|----------------|----------------|-----------------|-----------|----------|
| SQL Injection | 9 | 1 | 1 | 10 | 1 | **22/50** | LOW |
| DoS (depth) | 3 | 7 | 3 | 3 | 5 | **21/50** | **LOW** |
| DoS (complexity) | 3 | 5 | 4 | 5 | 4 | **21/50** | LOW |
| Memory safety | 10 | 1 | 1 | 10 | 2 | **24/50** | LOW |
| Dependencies | 8 | 3 | 3 | 10 | 4 | **28/50** | LOW |
| Privilege escalation | 10 | 1 | 1 | 5 | 1 | **18/50** | LOW |
| Data corruption | 8 | 2 | 2 | 9 | 3 | **24/50** | LOW |
| Info disclosure | 4 | 3 | 4 | 3 | 5 | **19/50** | LOW |

These scores date from 2025-12 and predate the binary JSONB implementation and issue #52.

---

## Out of Scope

The following are **NOT** covered by this threat model:

1. **PostgreSQL vulnerabilities** → Report to PostgreSQL Security Team
2. **Operating system vulnerabilities** → Report to OS vendor
3. **Network-level attacks** (TLS, firewall) → Infrastructure responsibility
4. **Physical attacks** → Data center security
5. **Social engineering** → Organizational policy

---

## Security Controls

### Defense in Depth

1. **Language Layer**: Rust memory safety
2. **Application Layer**: Type-safe pgrx bindings
3. **Database Layer**: PostgreSQL permissions, MVCC
4. **Testing Layer**: Differential and property tests on assertion-enabled servers
5. **Supply Chain**: signed SBOM, dependency audit

---

## Recommendations

### Immediate

1. Run a memory checker over the binary JSONB code

### Short-term (v0.4.0)

1. ✅ **Depth limit validation implemented** for functions that recurse
2. Add complexity limit for large documents
3. External security audit

### Long-term (v1.0.0)

1. Formal verification (Prusti/Kani)
2. SOC 2 certification
3. Bug bounty program (formal)

---

## Incident Response

See: [SECURITY.md](../../SECURITY.md) for vulnerability disclosure process.

---

**Review Schedule**: Quarterly (or after significant changes)
**Next Review**: 2026-03-12
**Owner**: FraiseQL Security Team
