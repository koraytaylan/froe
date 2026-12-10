# Clean-room spec: `javax.crypto` / `java.security` as froe needs it (AES modes and their exceptions, digest and key-factory name availability)

Behavioural specification of what froe must reproduce from the JDK's
cryptography providers, without reading OpenJDK source. Reference JVM: the
pinned image
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10+7, linux/amd64, default `java.security`, unlimited crypto
policy).

The algorithms themselves are public standards (FIPS 197 AES, SP 800-38A
CBC/ECB, PKCS #5/#7 padding, FIPS 180-4 SHA-2, RFC 1321 MD5, RC4 as in
PDFBox). froe's current AES (`tika/pdf/crypt/aes.rs`) is a FIPS 197
implementation and is **not** a transliteration of the JDK's
`com.sun.crypto.provider.AESCrypt`; what is JDK-specific, and specified
here, is the *observable provider behaviour around it*: which key lengths
are accepted, exception classes and messages, how much plaintext a
streaming decryption has released when it fails, and which algorithm names
the providers know. Origins of those facts: `com/sun/crypto/provider/
CipherCore.java`, `PKCS5Padding.java`, `AESCrypt.java`, `SunJCE.java`,
`sun/security/provider/SunEntries.java`, `sun/security/util/KnownOIDs.java`,
`javax/crypto/CipherInputStream.java` (all GPLv2 + Classpath Exception,
Oracle).

## 1. Scope

| Surface | froe consumer | Needed |
|---|---|---|
| `Cipher.getInstance("AES/CBC/PKCS5Padding")`, `init(DECRYPT_MODE, SecretKeySpec(key,"AES"), IvParameterSpec(iv))`, `update`* + `doFinal` | `tika/pdf/crypt/mod.rs` `decrypt_aes_other` (PDFBox `SecurityHandler.encryptDataAESother`, AESV2 and AESV3 crypt filters on strings/streams) | full plaintext, or the exception's `toString()` |
| Same cipher wrapped in `CipherInputStream`, copied to an output stream, the stream's end-of-data exception swallowed | `tika/pdf/crypt/mod.rs` `decrypt_aes_256` (PDFBox `encryptDataAES256`) | the bytes released before the failure |
| `AES/CBC/NoPadding` encrypt (zero-length to many blocks) and decrypt; `AES/ECB/NoPadding` decrypt | `tika/pdf/crypt/standard.rs` (ISO 32000-2 algorithms 2.A/2.B hash, `/OE` `/UE` unwrapping, `/Perms` check) | output or exception |
| `SecretKeySpec` + `Cipher.init` with a key of any length | all of the above | accept 16/24/32 bytes, else `InvalidKeyException` message |
| `Cipher.doFinal(null)` | `standard.rs` `validate_permissions` (missing `/Perms`) | throws `IllegalArgumentException` |
| `MessageDigest.getInstance(name)` succeeds? / `SecretKeyFactory.getInstance(name)` succeeds? | `writer/content_edit/users/validators.rs` `is_plain_text_password` (Oak `PasswordUtil.isPlainTextPassword` → `OakConstraint0024`) | name → known/unknown |
| `MessageDigest` SHA-256 / SHA-384 / SHA-512 / MD5 | `crate::sha256`, `tika/pdf/crypt/sha512.rs`, `crate::md5`, `writer/content_edit/users/password.rs` | standard digests (FIPS 180-4, RFC 1321) — no JDK specifics |

Not needed: encryption with padding, GCM, other ciphers, `SecureRandom`
reproduction (froe draws its own randomness; the outputs are logged, not
reproduced).

## 2. Required behaviour

### 2.1 Keys
- `SecretKeySpec(key, "AES")` accepts any non-empty array; `Cipher.init`
  rejects lengths other than 16, 24, 32 bytes with
  `java.security.InvalidKeyException` whose `toString()` is exactly
  `java.security.InvalidKeyException: Invalid AES key length: N bytes`
  (N decimal). PDFBox wraps it in `IOException(cause)`, so froe surfaces
  that `toString()` text as the I/O error message. (An empty key makes
  `SecretKeySpec` throw `IllegalArgumentException("Empty key")` — verify by
  probe whether any froe path can pass an empty key; currently file keys are
  never empty.)
- AES-256 is allowed (unlimited policy is the default).

### 2.2 `AES/CBC/PKCS5Padding` decryption (one-shot view)
Let `C` be the ciphertext after the 16-byte IV.
- `|C| == 0`: the result is empty, no exception (verify by probe:
  `update(new byte[0])` then `doFinal()` returns 0 bytes).
- `|C|` not a multiple of 16: `doFinal` throws
  `javax.crypto.IllegalBlockSizeException` with `toString()`
  `javax.crypto.IllegalBlockSizeException: Input length must be multiple of 16 when decrypting with padded cipher`.
- Otherwise CBC-decrypt (SP 800-38A §6.2) and check the PKCS #7 padding
  (RFC 5652 §6.3) on the final block: last byte `n` must satisfy
  `1 ≤ n ≤ 16`, `n ≤ |plaintext|`, and the last `n` bytes all equal `n`.
  If valid, strip them. If not, `doFinal` throws
  `javax.crypto.BadPaddingException` with `toString()`
  `javax.crypto.BadPaddingException: Given final block not properly padded. Such issues can arise if a bad key is used during decryption.`
- The check is the plain PKCS #7 rule above; no other validation.

### 2.3 Plaintext released before a failure (streaming)
When decrypting with padding through `update` calls (in any chunking —
`CipherInputStream` feeds 512-byte reads, PDFBox feeds its own buffers),
the provider never releases the final block before `doFinal`: across all
`update` calls the total released is the largest multiple of 16 that is
`≤ |C| − 16` (0 when `|C| ≤ 16`) — i.e. everything but at least one
trailing byte and the whole last complete block is held back. This total is
independent of chunk sizes (verify by probe with chunk sizes 1, 7, 16, 512,
`|C|`).

Consequences:
- AESV3 / AES-256 path (`CipherInputStream` copy, exception swallowed by
  PDFBox): on bad padding or a non-multiple length, the decrypted value is
  exactly the released prefix above (the plaintext of the first
  `⌊(|C|−16)/16⌋` blocks for `|C| > 16`; empty otherwise).
- AESV2 / AES-128 path (`update` + `doFinal`, exception wrapped in
  `IOException(cause)`): the operation fails with the exception's
  `toString()` as the message.

Verify by probe how `CipherInputStream` in 21.0.10 reports the padding
failure (`IOException` wrapping `BadPaddingException` from `read()`/
`close()`), and that PDFBox's swallowing leaves the released prefix — the
pinned vectors (`pdf-crypt`) already encode the outcome.

### 2.4 `AES/CBC/NoPadding` and `AES/ECB/NoPadding`
- Input length not a multiple of 16: `doFinal` throws
  `javax.crypto.IllegalBlockSizeException: Input length not multiple of 16 bytes`
  (`toString()` form), surfaced as an I/O error message.
- Otherwise plain CBC (with the given IV) or ECB over whole blocks; empty
  input gives empty output.
- `Cipher.doFinal(null)` (PDFBox when `/Perms` is absent) throws
  `IllegalArgumentException` (message "Null input buffer" — verify by
  probe; froe only reports the class).

### 2.5 Digest and key-factory name availability (Oak `PasswordUtil`)
`MessageDigest.getInstance(name)` / `SecretKeyFactory.getInstance(name)`
succeed exactly when some installed provider registers the name or an
alias for that service type. Lookup is **case-insensitive** (ASCII). The
installed providers are those listed in the image's `java.security` for
Linux; only `SUN` registers `MessageDigest`, only `SunJCE` registers
`PBKDF2…` `SecretKeyFactory`s.

Required known `MessageDigest` names (standard names and aliases) in
21.0.10 — the list must be **re-derived by the black-box dump in §4.3**,
not copied from source; the current set is: MD2, MD5, SHA-1 (aliases SHA,
SHA1), SHA-224 (SHA224), SHA-256 (SHA256), SHA-384 (SHA384), SHA-512
(SHA512), SHA-512/224 (SHA512/224), SHA-512/256 (SHA512/256), SHA3-224,
SHA3-256, SHA3-384, SHA3-512, each also reachable as its OID string and as
`OID.` + OID (OIDs: RFC 3279 / RFC 5754 / NIST CSOR registry; e.g. SHA-256
= 2.16.840.1.101.3.4.2.1).

Required known `SecretKeyFactory` names that begin with `PBKDF2`:
PBKDF2WithHmacSHA1, PBKDF2WithHmacSHA224, PBKDF2WithHmacSHA256,
PBKDF2WithHmacSHA384, PBKDF2WithHmacSHA512, PBKDF2WithHmacSHA512/224,
PBKDF2WithHmacSHA512/256 (case-insensitive; again re-derive by dump). Their
OID aliases never begin with `PBKDF2`, which matters because Oak routes a
name to `SecretKeyFactory` only when it begins with the case-sensitive
prefix `PBKDF2` and to `MessageDigest` otherwise (Oak logic, Apache-2.0).

## 3. Public references

- FIPS 197 (AES), NIST SP 800-38A (CBC, ECB), RFC 5652 §6.3 and RFC 8018
  §6.1.1 (PKCS #7 / PKCS #5 padding), FIPS 180-4, RFC 1321.
- Java SE 21 Javadoc: `javax.crypto.Cipher` (`update`, `doFinal`,
  `IllegalBlockSizeException`, `BadPaddingException`),
  `javax.crypto.CipherInputStream`, `javax.crypto.spec.SecretKeySpec`,
  `java.security.MessageDigest.getInstance`,
  `javax.crypto.SecretKeyFactory.getInstance`,
  `java.security.Security.getProviders`, `Provider.getServices`.
- "Java Security Standard Algorithm Names" (Java SE 21 documentation).
- JDK 21 "JDK Providers Documentation" (SUN, SunJCE algorithm tables).
- ISO 32000-1 §7.6 and ISO 32000-2 §7.6.4.3 (algorithms 2.A, 2.B, 13) and
  PDFBox 2.0.35 `SecurityHandler`, `StandardSecurityHandler`
  (Apache-2.0) for the call sites.

## 4. Black-box probe plan

1. `AesProbe.java`: for random keys (lengths 0, 1, 15, 16, 17, 24, 31, 32,
   33), random IVs and ciphertext lengths 0..80 (and a few large), print:
   the `init` exception `toString()`; for padded decryption, the
   concatenated `update` output length per chunking (1, 7, 16, 512, all),
   then `doFinal` output hex or exception `toString()`. Generate valid
   paddings (encrypt random plaintext) and corrupt them (flip last byte to
   0, 17, 255, a wrong-but-in-range value, one wrong byte inside the pad).
2. `CipherInputStream` over the same inputs, reading with a 4096-byte copy
   loop: print bytes delivered before the exception and the exception
   class/cause.
3. `NamesDump.java`: for every provider in `Security.getProviders()`, for
   every `Provider.Service` of type `MessageDigest` and `SecretKeyFactory`,
   print the algorithm and all aliases (aliases via
   `provider.getProperty("Alg.Alias.<type>.<alias>")` enumeration over
   `provider.keySet()`); additionally confirm by calling `getInstance` on
   each printed name in upper/lower/mixed case, and on a list of near-miss
   names (`SHA-2`, `SHA3`, `PBKDF2WithHmacMD5`, `OID.` + bogus OID) to
   confirm they fail. Store the result as a data file and generate the
   froe table from it.
4. `NoPaddingProbe.java`: CBC/ECB NoPadding with lengths 0..48 and
   `doFinal(null)` exception class and message.

## 5. Existing froe tests and fixtures that must keep passing

- `crates/froe/src/tika/pdf/crypt/aes.rs` tests (FIPS 197 examples, key
  length refusal message, hold-back on failure).
- `crates/froe/src/tika/pdf/crypt/tests.rs` with
  `crates/froe/tests/fixtures/tika/pdf-crypt.pack.zip`
  (`pdf-crypt/README.md`: 1519 handler cases + document vectors from the
  image; black-box).
- `crates/froe/src/writer/content_edit/users/tests/validators.rs`,
  `tests/creation.rs`, `tests/calls.rs`, `users/tests.rs`
  (`OakConstraint0024` plain-text password decisions).
- Generator: `crates/froe/tests/fixtures/tika/generator/GenPdfCrypt.java`.

## 6. Acceptance criteria

- AES outputs and exception texts match §4.1/§4.2/§4.4 probe output for
  every case.
- The name tables are generated from the §4.3 dump and match it exactly
  (case-insensitive membership).
- All §5 tests pass unchanged.
