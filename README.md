# @kongyo2/similarity-ts

[![npm version](https://img.shields.io/npm/v/@kongyo2/similarity-ts.svg)](https://www.npmjs.com/package/@kongyo2/similarity-ts)
[![npm downloads](https://img.shields.io/npm/dm/@kongyo2/similarity-ts.svg)](https://www.npmjs.com/package/@kongyo2/similarity-ts)
[![CI](https://github.com/kongyo2/similarity/actions/workflows/ci.yml/badge.svg)](https://github.com/kongyo2/similarity/actions/workflows/ci.yml)
[![node](https://img.shields.io/node/v/@kongyo2/similarity-ts.svg)](https://www.npmjs.com/package/@kongyo2/similarity-ts)
[![license](https://img.shields.io/npm/l/@kongyo2/similarity-ts.svg)](https://github.com/kongyo2/similarity/blob/main/LICENSE)
[![DeepWiki](https://img.shields.io/badge/DeepWiki-kongyo2%2Fsimilarity-blue.svg?logo=data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACwAAAAyCAYAAAAnWDnqAAAAAXNSR0IArs4c6QAAA05JREFUaEPtmUtyEzEQhtWTQyQLHNak2AB7ZnyXZMEjXMGeK/AIi+QuHrMnbChYY7MIh8g01fJoopFb0uhhEqqcbWTp06/uv1saEDv4O3n3dV60RfP947Mm9/SQc0ICFQgzfc4CYZoTPAswgSJCCUJUnAAoRHOAUOcATwbmVLWdGoH//PB8mnKqScAhsD0kYP3j/Yt5LPQe2KvcXmGvRHcDnpxfL2zOYJ1mFwrryWTz0advv1Ut4CJgf5uhDuDj5eUcAUoahrdY/56ebRWeraTjMt/00Sh3UDtjgHtQNHwcRGOC98BJEAEymycmYcWwOprTgcB6VZ5JK5TAJ+fXGLBm3FDAmn6oPPjR4rKCAoJCal2eAiQp2x0vxTPB3ALO2CRkwmDy5WohzBDwSEFKRwPbknEggCPB/imwrycgxX2NzoMCHhPkDwqYMr9tRcP5qNrMZHkVnOjRMWwLCcr8ohBVb1OMjxLwGCvjTikrsBOiA6fNyCrm8V1rP93iVPpwaE+gO0SsWmPiXB+jikdf6SizrT5qKasx5j8ABbHpFTx+vFXp9EnYQmLx02h1QTTrl6eDqxLnGjporxl3NL3agEvXdT0WmEost648sQOYAeJS9Q7bfUVoMGnjo4AZdUMQku50McDcMWcBPvr0SzbTAFDfvJqwLzgxwATnCgnp4wDl6Aa+Ax283gghmj+vj7feE2KBBRMW3FzOpLOADl0Isb5587h/U4gGvkt5v60Z1VLG8BhYjbzRwyQZemwAd6cCR5/XFWLYZRIMpX39AR0tjaGGiGzLVyhse5C9RKC6ai42ppWPKiBagOvaYk8lO7DajerabOZP46Lby5wKjw1HCRx7p9sVMOWGzb/vA1hwiWc6jm3MvQDTogQkiqIhJV0nBQBTU+3okKCFDy9WwferkHjtxib7t3xIUQtHxnIwtx4mpg26/HfwVNVDb4oI9RHmx5WGelRVlrtiw43zboCLaxv46AZeB3IlTkwouebTr1y2NjSpHz68WNFjHvupy3q8TFn3Hos2IAk4Ju5dCo8B3wP7VPr/FGaKiG+T+v+TQqIrOqMTL1VdWV1DdmcbO8KXBz6esmYWYKPwDL5b5FA1a0hwapHiom0r/cKaoqr+27/XcrS5UwSMbQAAAABJRU5ErkJggg==)](https://deepwiki.com/kongyo2/similarity)
![CodeRabbit Pull Request Reviews](https://img.shields.io/coderabbit/prs/github/kongyo2/similarity?utm_source=oss&utm_medium=github&utm_campaign=kongyo2%2Fsimilarity&labelColor=171717&color=FF570A&link=https%3A%2F%2Fcoderabbit.ai&label=CodeRabbit+Reviews)

TypeScript-only similarity analyzer, a fork of
[mizchi/similarity](https://github.com/mizchi/similarity). It reports
functions, types and classes that are the same code written twice, even
when the copy was renamed or rewritten.

## Quick start

```bash
npx @kongyo2/similarity-ts .
```

Scans `.ts`, `.tsx`, `.mts` and `.cts` files, except `node_modules`, `dist`,
`coverage` and what `.gitignore` ignores. Needs Node.js 20 or later.

## Refactor with AI

Use the following prompt with your AI coding assistant:

```text
Run `npx @kongyo2/similarity-ts .` to detect semantic code similarities.
Execute this command, analyze the duplicate code patterns, and create a refactoring plan.
```

## What it compares

| Mode | Compares |
| --- | --- |
| `functions` | Functions and methods that have a name |
| `types` | Interfaces and type aliases |
| `classes` | Classes |
| `overlap` | Fragments inside functions, as written |

Each pair gets a similarity from 0 to 1 and is reported from 0.8. Three or
more copies of one thing are grouped into a cluster.

Renamed variables and differences in style do not count:

- `function f() {…}` ⇔ `const f = () => {…}` ⇔ a method
- `forEach` ⇔ `for…of` ⇔ an index loop; a loop that collects ⇔ `map` or `filter`
- `if (!x) return; …` ⇔ `if (x) { … }`; `c ? a : b` ⇔ `if`/`else`; `switch` ⇔ `else if`
- `p.then((v) => …)` ⇔ `const v = await p; …`
- `interface` ⇔ `type`; members in any order; `T[]` ⇔ `Array<T>`; `x?: T` ⇔ `x: T | undefined`

Differences in behavior do: another callee, operator or kind of loop,
swapped operands or arguments, `async` against sync. A copy that differs only
in a literal, or has one more statement, is usually still reported.

## Options

| Option | Default | Description |
| --- | --- | --- |
| `--modes <list>` | `functions,types,classes,overlap` | Modes to run |
| `-t, --threshold <number>` | `0.8` | Lowest similarity to report, from 0 to 1 |
| `--same-file-only`, `--cross-file-only` | off | Only pairs within one file, or only across files |
| `--extensions <list>` | `ts,tsx,mts,cts` | File extensions to scan |
| `--exclude <pattern>` | none | Gitignore-style pattern to leave out; repeatable |
| `--min-lines <number>` | `3` | Smallest function to compare, in lines |
| `--min-tokens <number>` | none | Smallest function to compare, in syntax nodes; replaces `--min-lines` |
| `--no-size-penalty` | off | Do not lower the scores of short functions |
| `--types-only <kind>` | `all` | Compare only `interface` or only `type` declarations |
| `--no-allow-cross-kind` | off | Do not pair an interface with a type alias |
| `--type-literals` | off | Also compare inline object types |
| `--overlap-min-window <number>` | `8` | Smallest fragment, in syntax nodes |
| `--overlap-max-window <number>` | `30` | Largest fragment, in syntax nodes |
| `--overlap-size-tolerance <number>` | `0.2` | How far the sizes of two fragments may differ, from 0 to 1 |
| `--format <pretty\|json>` | `pretty` | Report format |
| `--output <path>` | none | Write the report to a file |
| `--fail-on-duplicates` | off | Exit with status 1 when a pair is reported |
| `--fail-on-warnings` | off | Exit with status 1 when there is a warning |

A `// similarity-ignore` comment directly above a declaration keeps it out of
the report.

## Library

```ts
import { analyzeProject } from "@kongyo2/similarity-ts";

const report = await analyzeProject({ paths: ["src"], threshold: 0.85 });
console.log(report.clusters, report.results);
```

Takes `AnalyzeProjectOptions` and resolves to the `AnalyzeReport` that
`--format json` prints.

## Development

The engine is Rust (`native/`) compiled to WebAssembly; the command line and
the library are TypeScript (`src/`). Working on it takes Node.js 22.18 or
later, Rust with the `wasm32-unknown-unknown` target, and
[wasm-pack](https://rustwasm.github.io/wasm-pack/).

```bash
npm ci
npm run build:wasm
npm test
cargo test --manifest-path native/Cargo.toml --workspace
```

`npm test` fails when a labeled pair in `bench/` is classified wrongly;
`npm run bench:accuracy` prints the results.

## References

The function score is **TSED** (Tree Similarity of Edit Distance),
`max(1 − δ / MaxNodes(G1, G2), 0)`, where δ is the edit distance between two
syntax trees. The papers that define it compute δ with APTED; here δ is a
top-down distance between normalized trees, and differences in behavior cap
the score. APTED's edit script tells which local of one function is which of
the other and what was replaced; nodes that moved are matched by what they
have in common, as in GumTree. The weights (rename 0.3, delete 1.0, insert
1.0) are calibrated on the labeled corpus. Which rewrites count as equal
follows the work on clone and plagiarism detectors below.

- Yewei Song, Cedric Lothritz, Daniel Tang, Tegawendé F. Bissyandé, and
  Jacques Klein. 2024. *Revisiting Code Similarity Evaluation with
  Abstract Syntax Tree Edit Distance.* In Proceedings of the 62nd Annual
  Meeting of the Association for Computational Linguistics (Volume 2:
  Short Papers). TSED for programming languages, and the influence of its
  operation weights.
  [ACL Anthology 2024.acl-short.3](https://aclanthology.org/2024.acl-short.3/)
  · [arXiv:2404.08817](https://arxiv.org/abs/2404.08817)
- Yewei Song, Saad Ezzini, Xunzhu Tang, Cedric Lothritz, Jacques Klein,
  Tegawendé Bissyandé, Andrey Boytsov, Ulrick Ble, and Anne Goujon. 2024.
  *Enhancing Text-to-SQL Translation for Financial System Design.* In
  ICSE-SEIP '24. The paper that introduced TSED, for SQL queries.
  [arXiv:2312.14725](https://arxiv.org/abs/2312.14725)
- Mateusz Pawlik and Nikolaus Augsten. 2015. *Efficient Computation of
  the Tree Edit Distance.* ACM Transactions on Database Systems 40(1), and
  2016. *Tree edit distance: Robust and memory-efficient.* Information
  Systems 56. The APTED algorithms.
- Jean-Rémy Falleri, Floréal Morandat, Xavier Blanc, Matias Martinez, and
  Martin Monperrus. 2014. *Fine-grained and Accurate Source Code
  Differencing.* In ASE '14. GumTree: edit scripts for syntax trees in
  which nodes move.
  [doi:10.1145/2642937.2642982](https://doi.org/10.1145/2642937.2642982)
- Brenda S. Baker. 1995. *On Finding Duplication and Near-Duplication in
  Large Software Systems.* In Proceedings of the 2nd Working Conference on
  Reverse Engineering. Code that is the same except for a systematic
  substitution of one set of names for another.
  [doi:10.1109/WCRE.1995.514697](https://doi.org/10.1109/WCRE.1995.514697)
- Chanchal K. Roy and James R. Cordy. 2009. *A Mutation/Injection-Based
  Automatic Framework for Evaluating Code Clone Detection Tools.* In ICST
  Workshops. Measuring a detector on edited copies.
  [doi:10.1109/ICSTW.2009.18](https://doi.org/10.1109/ICSTW.2009.18)
- Zhiwei Xu, Weixian Deng, Xuyang Liu, Xiaolin Peng, Jiabao Gao, Tian
  Qiu, Hai Wan, and Xibin Zhao. 2026. *Characterizing Robustness in
  Semantic Code Clone Detection.* SCT, 51 behavior-preserving operators
  organized by code level, target and kind of edit.
  [arXiv:2606.25272](https://arxiv.org/abs/2606.25272)
- Weiwei Zhang, Shengjian Guo, Hongyu Zhang, Yulei Sui, Yinxing Xue, and
  Yun Xu. 2023. *Challenging Machine Learning-Based Clone Detectors via
  Semantic-Preserving Code Transformations.* IEEE Transactions on
  Software Engineering 49(5). CloneGen and its 15 transformation
  operators.
  [arXiv:2111.10793](https://arxiv.org/abs/2111.10793)
- Robin Maisch, Larissa Schmid, Timur Sağlam, and Nils Niehues. 2026.
  *Same Same But Different: Preventing Refactoring Attacks on Software
  Plagiarism Detection.* In Proceedings of the 48th International
  Conference on Software Engineering (ICSE '26). Normalizing programs
  against the refactorings an obfuscator applies.
  [arXiv:2510.25057](https://arxiv.org/abs/2510.25057)
- Fahad Ebrahim and Mike Joy. 2026. *Can Code Evaluation Metrics Detect
  Code Plagiarism?* TSED and four other metrics across six levels of
  program modification.
  [arXiv:2604.25778](https://arxiv.org/abs/2604.25778)
- Ashish Hooda, Mihai Christodorescu, Chuangang Ren, Aaron Wilson,
  Kassem Fawaz, and Somesh Jha. 2025. *Auto-SPT: Automating Semantic
  Preserving Transformations for Code.* Generated transformations, and
  why their diversity matters to a detector.
  [arXiv:2512.06042](https://arxiv.org/abs/2512.06042)

## License

[MIT](LICENSE)
