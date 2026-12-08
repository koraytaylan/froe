# Content edits

> **Status:** plan 0011 in progress. The edit format
> (`crates/froe/src/writer/content_edit/`) and `froe get` have landed. The
> commands that apply edits — `froe apply` and the one-shot `set`, `remove`,
> `move` and `copy` — land with task 1111, and their operator documentation
> with task 1114.

## Reading: `froe get`

`froe get` is read-only and safe against a live repository. It prints one
node — or with `PATH/@NAME` one property — as a single line in the format
below, so what it prints can be edited and applied:

```console
$ froe get /path/to/segmentstore /content/site/en/jcr:content
{"primaryType":"cq:PageContent","properties":{"jcr:title":{"type":"String","value":"Home"}, …}}
$ froe get /path/to/segmentstore /content/site/en/jcr:content/@jcr:title
{"type":"String","value":"Home"}
$ froe get /path/to/segmentstore /content/site/en --depth 2
$ froe get /path/to/segmentstore /content/site/en --checkpoint <name>
$ froe get /path/to/segmentstore /content/site/en --revision <record from froe journal>
```

The path is resolved through the child maps one segment at a time, so a read
costs in proportion to the path's depth, not the store's size. Binaries are
printed as `{"record":…,"length":…}` references, never as content. Hidden
(`:`-prefixed) properties and children are Oak's bookkeeping and are left
out; `froe node` shows them. A missing node, property or checkpoint exits
with status 1 and a message on standard error.

An edit batch is a file of JSON lines: one operation per line, blank lines
skipped. The batch is one commit — every operation applies or none does —
and each operation sees the effect of the ones before it, as successive JCR
`Session` calls before one `save()` do.

## Operations

| `op` | Fields | Effect |
|---|---|---|
| `set` | `path`, `property`, `value` | Set a property, replacing any of the same name |
| `remove-property` | `path`, `property` | Remove a property |
| `add-node` | `path`, `primaryType`, optional `mixins`, `properties`, `children` | Add a node (and nested children) where none exists |
| `remove-node` | `path` | Remove a node and its subtree |
| `move` | `from`, `to` | Move a subtree, keeping its identifiers |
| `copy` | `from`, `to` | Copy a subtree as JCR's workspace copy does |
| `rename` | `path`, `name` | Rename a node in place, keeping its position |
| `order-before` | `path`, `before` (sibling name, or `null` for last) | Reorder a node among its siblings |
| `set-mixins` | `path`, `mixins` | Replace a node's mixin types |
| `test` | `path` and one of `exists`; `property` + `equals`; `property` + `absent: true` — or `head` alone | Abort the whole batch unless the condition holds |

`jcr:primaryType` and `jcr:mixinTypes` are never set as properties; they
have their own fields (`primaryType`, `mixins`, `set-mixins`).

```json
{"op":"test","path":"/content/site/en/jcr:content","property":"jcr:title","equals":{"type":"String","value":"Home"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"jcr:title","value":{"type":"String","value":"Welcome"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"cq:tags","value":{"type":"String","values":["a","b"]}}
{"op":"set","path":"/content/dam/x.png/jcr:content/renditions/original/jcr:content","property":"jcr:data","value":{"type":"Binary","value":{"file":"./x.png"}}}
{"op":"remove-property","path":"/content/site/en/jcr:content","property":"legacy"}
{"op":"add-node","path":"/content/site/en/new","primaryType":"cq:Page","children":{"jcr:content":{"primaryType":"cq:PageContent","properties":{"jcr:title":{"type":"String","value":"New"}}}}}
{"op":"move","from":"/content/site/en/old","to":"/content/site/archive/old"}
{"op":"order-before","path":"/content/site/en/new","before":"about"}
{"op":"remove-node","path":"/content/site/en/obsolete"}
```

## Values

Every property names its JCR type, using JCR's own type names: `String`,
`Binary`, `Long`, `Double`, `Date`, `Boolean`, `Name`, `Path`, `Reference`,
`WeakReference`, `URI`, `Decimal`. A single-valued property is
`{"type":T,"value":v}`; a multi-valued one `{"type":T,"values":[…]}`, which
may be empty. `"value":"a"` and `"values":["a"]` are different properties,
as they are to Oak.

| Type | JSON | Accepted |
|---|---|---|
| `Long` | integer | within 64 bits, read exactly (not through a double) |
| `Double` | number, or `"NaN"`, `"Infinity"`, `"-Infinity"` | finite numbers; stored as Java's `Double.toString` renders them |
| `Boolean` | `true` / `false` | |
| `Date` | string | only Jackrabbit's `±YYYY-MM-DDThh:mm:ss.SSSTZD`, what Oak's `ISO8601.parse` accepts |
| `Decimal` | string | what `new BigDecimal(text)` accepts; stored in `BigDecimal.toString` form (`"1e3"` becomes `"1E+3"`) |
| `Name`, `Path`, `Reference`, `WeakReference` | string | non-empty |
| `String`, `URI` | string | anything |
| `Binary` | object | one of the sources below |

Binary sources:

- `{"file":"./x.png"}` — streamed from a file when the batch is applied.
- `{"base64":"…"}` — standard padded base64 carried in the line.
- `{"record":"<segment-uuid>.<record>","length":n}` — an existing
  segment-stored binary kept by record identity; this is what `froe get`
  prints, so a printed node round-trips without copying content.
- `{"external":"<blob id>"}` — an existing external blob reference.

## What the format refuses

Parsing refuses the batch at the first invalid line, naming the line and
the field (for example `line 4: value.values[2]: must be a string`):

- malformed JSON, invalid UTF-8, lone surrogates, a line over 64 MiB, or
  nesting over 256 levels;
- unknown fields and duplicate keys — a misspelled field must not silently
  drop a constraint;
- paths that are not absolute and normalized, and names that are empty,
  `.`/`..`, hidden (`:`-prefixed, Oak's own bookkeeping), carry a
  same-name-sibling index, or contain `/`, `|`, `*` or a control character;
- values whose JSON shape or text does not fit their type.

What needs the repository — whether nodes exist, node-type rules,
references, index constraints, and the hooks froe refuses to emulate — is
judged when the batch is planned against the store.
