/**
 * Mutation benchmark: twins and copies made from real code.
 *
 * The labeled corpus (`bench/`) pins what the engine is known to handle.
 * This measures what it does with code nobody wrote for it. Functions are
 * taken out of the directories it is given, one thing is changed in each,
 * and the original is compared with the changed one at the CLI defaults:
 *
 *   - a *twin* has one name, operator, variable or pair of arguments that
 *     is another one, or does with two of its parameters what the original
 *     does with the other of the two. It does something else and should not
 *     be reported.
 *   - a *copy* has one statement or one parameter more, or its parameters in
 *     another order. It is what the report is for and should be in it.
 *
 * The labels follow from how the pairs are made, so a few are wrong: a
 * change can happen to change nothing. The idea of measuring a clone
 * detector on edited copies is Roy and Cordy's (see the README).
 *
 * Usage:
 *   tsx scripts/mutation-benchmark.ts <directory>...
 *     --per-file <n>  functions taken from each file (default 3)
 *     --wrong         also list the pairs that are not reported as labeled
 */

import fs from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import process from "node:process";
import { parseArgs } from "node:util";
import ts from "typescript";
import {
  DEFAULT_MIN_LINES,
  DEFAULT_OVERLAP_MAX_WINDOW,
  DEFAULT_OVERLAP_MIN_WINDOW,
  DEFAULT_OVERLAP_SIZE_TOLERANCE,
  DEFAULT_THRESHOLD,
} from "../src/defaults.js";
import { analyzeWithWasm } from "../src/engine/wasm.js";
import { collectTypeScriptFiles } from "../src/utils/files.js";

/**
 * The length, in lines, of the function bodies that are taken, and from
 * which on they count as long: in a short one, a statement more is a good
 * part of the function.
 */
const MIN_BODY_LINES = 5;
const LONG_BODY_LINES = 10;
const MAX_BODY_LINES = 60;

/** What an operator is replaced by, by the kind of change that is. */
const OPERATORS: Record<string, Partial<Record<ts.SyntaxKind, string>>> = {
  "an arithmetic operator": {
    [ts.SyntaxKind.PlusToken]: "-",
    [ts.SyntaxKind.MinusToken]: "+",
    [ts.SyntaxKind.AsteriskToken]: "/",
    [ts.SyntaxKind.SlashToken]: "*",
    [ts.SyntaxKind.PlusEqualsToken]: "-=",
    [ts.SyntaxKind.MinusEqualsToken]: "+=",
  },
  "the boundary of a comparison": {
    [ts.SyntaxKind.LessThanToken]: "<=",
    [ts.SyntaxKind.LessThanEqualsToken]: "<",
    [ts.SyntaxKind.GreaterThanToken]: ">=",
    [ts.SyntaxKind.GreaterThanEqualsToken]: ">",
  },
  "an equality": {
    [ts.SyntaxKind.EqualsEqualsEqualsToken]: "!==",
    [ts.SyntaxKind.ExclamationEqualsEqualsToken]: "===",
  },
  "a logical operator": {
    [ts.SyntaxKind.AmpersandAmpersandToken]: "||",
    [ts.SyntaxKind.BarBarToken]: "&&",
    [ts.SyntaxKind.QuestionQuestionToken]: "||",
  },
};

/** Calls that give the same result for their arguments in any order. */
const SYMMETRIC_CALL = /^Math\.(?:max|min|hypot)$|\.substring$/;

type Label = "twin" | "copy";

/** A function of the scanned code and what a declaration of it takes. */
interface TakenFunction {
  /** `path:line`. */
  place: string;
  sourceFile: ts.SourceFile;
  node: ts.FunctionLikeDeclaration;
  body: ts.Block;
  isLong: boolean;
  parameters: string[];
  isAsync: boolean;
}

interface Change {
  /** What is another one, or what there is more. */
  kind: string;
  label: Label;
  body: string;
  parameters: string[];
}

interface Outcome {
  kind: string;
  label: Label;
  place: string;
  isLong: boolean;
  reported: boolean;
  /** The lines that differ. */
  difference: string[];
}

type Random = (below: number) => number;

/** The same numbers in every run. */
function repeatableRandom(): Random {
  let state = 42;
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return state % below;
  };
}

function pick<T>(items: readonly T[], random: Random): T | undefined {
  return items.length === 0 ? undefined : items[random(items.length)];
}

function functionsOf(sourceFile: ts.SourceFile, file: string): TakenFunction[] {
  const found: TakenFunction[] = [];
  const visit = (node: ts.Node): void => {
    ts.forEachChild(node, visit);
    const isTaken =
      ts.isFunctionDeclaration(node) ||
      ts.isMethodDeclaration(node) ||
      ts.isFunctionExpression(node) ||
      ts.isArrowFunction(node);
    if (!isTaken || !node.body || !ts.isBlock(node.body)) {
      return;
    }
    // A `yield` needs a generator around it, which is another declaration.
    if (!ts.isArrowFunction(node) && node.asteriskToken) {
      return;
    }
    const lines = node.body.getText(sourceFile).split("\n").length;
    if (lines < MIN_BODY_LINES || lines > MAX_BODY_LINES) {
      return;
    }
    const { line } = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile));
    found.push({
      place: `${file}:${line + 1}`,
      sourceFile,
      node,
      body: node.body,
      isLong: lines >= LONG_BODY_LINES,
      parameters: node.parameters.map((parameter) => parameter.getText(sourceFile)),
      isAsync: (ts.getModifiers(node) ?? []).some(
        (modifier) => modifier.kind === ts.SyntaxKind.AsyncKeyword,
      ),
    });
  };
  visit(sourceFile);
  return found;
}

/** The text of the body with some of its nodes replaced. */
function bodyWith(taken: TakenFunction, edits: [node: ts.Node, text: string][]): string {
  const { body, sourceFile } = taken;
  const offset = body.getStart(sourceFile);
  let text = body.getText(sourceFile);
  const fromTheEnd = [...edits].sort(([left], [right]) => right.pos - left.pos);
  for (const [node, replacement] of fromTheEnd) {
    const [start, end] = [node.getStart(sourceFile) - offset, node.getEnd() - offset];
    text = text.slice(0, start) + replacement + text.slice(end);
  }
  return text;
}

/** Whether an identifier reads a variable, rather than name something. */
function isRead(identifier: ts.Identifier): boolean {
  const { parent } = identifier;
  if (ts.isPropertyAccessExpression(parent) || ts.isPropertyAssignment(parent)) {
    return parent.name !== identifier;
  }
  if (ts.isVariableDeclaration(parent)) {
    return parent.name !== identifier;
  }
  if (ts.isBinaryExpression(parent)) {
    const isTarget =
      parent.left === identifier && parent.operatorToken.kind === ts.SyntaxKind.EqualsToken;
    return !isTarget;
  }
  return !(
    ts.isShorthandPropertyAssignment(parent) ||
    ts.isParameter(parent) ||
    ts.isBindingElement(parent) ||
    ts.isTypeNode(parent)
  );
}

/** What the function is given: its parameters, and what it takes by a key. */
function givenNames(node: ts.FunctionLikeDeclaration): string[] {
  return node.parameters.flatMap(({ name }) => {
    if (ts.isIdentifier(name)) {
      return name.text === "this" ? [] : [name.text];
    }
    const elements = ts.isObjectBindingPattern(name) ? [...name.elements] : [];
    return elements.flatMap((element) =>
      ts.isIdentifier(element.name) && !element.dotDotDotToken ? [element.name.text] : [],
    );
  });
}

/** The body with two of the given names in each other's place throughout. */
function withTwoSwapped(taken: TakenFunction): string | undefined {
  const mentions = new Map<string, [node: ts.Node, text: (other: string) => string][]>();
  const declared = new Set<string>();
  const visit = (child: ts.Node): void => {
    ts.forEachChild(child, visit);
    if (!ts.isIdentifier(child)) {
      return;
    }
    const { parent, text } = child;
    const isKey =
      (ts.isPropertyAccessExpression(parent) && parent.name === child) ||
      (ts.isBindingElement(parent) && parent.propertyName === child) ||
      ts.isTypeNode(parent) ||
      ts.isTypeElement(parent) ||
      ((ts.isObjectLiteralElement(parent) || ts.isClassElement(parent)) &&
        parent.name === child &&
        !ts.isShorthandPropertyAssignment(parent));
    if (isKey) {
      return;
    }
    const isDeclared =
      (ts.isVariableDeclaration(parent) ||
        ts.isParameter(parent) ||
        ts.isBindingElement(parent) ||
        ts.isFunctionLike(parent)) &&
      parent.name === child;
    if (isDeclared) {
      declared.add(text);
    }
    const isShorthand = ts.isShorthandPropertyAssignment(parent);
    const replaced = (other: string): string => (isShorthand ? `${text}: ${other}` : other);
    mentions.set(text, [...(mentions.get(text) ?? []), [child, replaced]]);
  };
  ts.forEachChild(taken.body, visit);

  const used = givenNames(taken.node).filter((name) => mentions.has(name) && !declared.has(name));
  const [one, two] = used;
  if (one === undefined || two === undefined) {
    return undefined;
  }
  const edits = [[one, two] as const, [two, one] as const].flatMap(([name, other]) =>
    (mentions.get(name) ?? []).map(([node, text]): [ts.Node, string] => [node, text(other)]),
  );
  return bodyWith(taken, edits);
}

/** One twin for each kind of change the function has a place for. */
function twinsOf(taken: TakenFunction, random: Random): Change[] {
  const { body, node, sourceFile } = taken;
  const variables = new Set<string>();
  const [methods, properties] = [new Set<string>(), new Set<string>()];
  const isCalled = (access: ts.PropertyAccessExpression): boolean =>
    ts.isCallExpression(access.parent) && access.parent.expression === access;

  for (const { name } of node.parameters) {
    if (ts.isIdentifier(name) && name.text !== "this") {
      variables.add(name.text);
    }
  }
  const collect = (child: ts.Node, isOwn: boolean): void => {
    if (ts.isPropertyAccessExpression(child)) {
      (isCalled(child) ? methods : properties).add(child.name.text);
    }
    if (isOwn && ts.isVariableDeclaration(child) && ts.isIdentifier(child.name)) {
      variables.add(child.name.text);
    }
    const isStillOwn = isOwn && !ts.isFunctionLike(child);
    ts.forEachChild(child, (grandchild) => collect(grandchild, isStillOwn));
  };
  collect(body, true);

  const places = new Map<string, [node: ts.Node, text: string][][]>();
  const offer = (kind: string, ...edits: [node: ts.Node, text: string][]): void => {
    places.set(kind, [...(places.get(kind) ?? []), edits]);
  };
  const offerOther = (kind: string, name: ts.Node, used: string, all: Set<string>): void => {
    const other = pick([...all].filter((candidate) => candidate !== used), random);
    if (other !== undefined) {
      offer(`${kind}: another of the function`, [name, other]);
    }
  };
  const visit = (child: ts.Node): void => {
    ts.forEachChild(child, visit);
    if (ts.isBinaryExpression(child)) {
      const { operatorToken } = child;
      // A `+` that may join strings has no `-` to be mistaken for.
      const joins =
        operatorToken.kind === ts.SyntaxKind.PlusToken &&
        /["'`]/.test(child.getText(sourceFile));
      for (const [kind, replacements] of Object.entries(OPERATORS)) {
        const replacement = replacements[operatorToken.kind];
        if (replacement !== undefined && !joins) {
          offer(kind, [operatorToken, replacement]);
        }
      }
    } else if (
      ts.isPrefixUnaryExpression(child) &&
      child.operator === ts.SyntaxKind.ExclamationToken
    ) {
      offer("a negation dropped", [child, child.operand.getText(sourceFile)]);
    } else if (ts.isPropertyAccessExpression(child)) {
      const [kind, all] = isCalled(child) ? ["a method", methods] : ["a property", properties];
      offer(`${kind}: a new name`, [child.name, `${child.name.text}Other`]);
      offerOther(kind, child.name, child.name.text, all);
    } else if (ts.isIdentifier(child) && variables.has(child.text) && isRead(child)) {
      offerOther("a variable", child, child.text, variables);
    } else if (ts.isCallExpression(child)) {
      const [first, second] = child.arguments;
      const isSymmetric = SYMMETRIC_CALL.test(child.expression.getText(sourceFile));
      if (first && second && !isSymmetric) {
        const [left, right] = [first.getText(sourceFile), second.getText(sourceFile)];
        if (left !== right && !ts.isSpreadElement(first) && !ts.isSpreadElement(second)) {
          offer("two arguments swapped", [first, right], [second, left]);
        }
      }
    }
  };
  ts.forEachChild(body, visit);

  const { parameters } = taken;
  const twin = (kind: string, changed: string): Change => ({
    kind,
    label: "twin",
    body: changed,
    parameters,
  });
  const twins = [...places].flatMap(([kind, candidates]) => {
    const edits = pick(candidates, random);
    return edits ? [twin(kind, bodyWith(taken, edits))] : [];
  });
  const swapped = withTwoSwapped(taken);
  return swapped === undefined ? twins : [...twins, twin("two parameters swapped", swapped)];
}

/** Copies that do one thing more, of a function that does three. */
function copiesOf(taken: TakenFunction, random: Random): Change[] {
  const { body, parameters, sourceFile } = taken;
  const [first, ...others] = body.statements;
  const middle = pick(others, random);
  if (!first || !middle || others.length < 2) {
    return [];
  }
  // A name the function has not: a second `context` would be no copy of it.
  const written = `${parameters.join(" ")} ${body.getText(sourceFile)}`;
  const unused = (name: string): string =>
    new RegExp(`\\b${name}\\b`).test(written) ? unused(`${name}2`) : name;
  const before = (statement: ts.Statement, added: string): string =>
    bodyWith(taken, [[statement, `${added}\n${statement.getText(sourceFile)}`]]);
  const copy = (kind: string, changed: string, taking = parameters): Change => ({
    kind,
    label: "copy",
    body: changed,
    parameters: taking,
  });
  // `this` stays first, and a rest parameter last.
  const own = parameters.findIndex((parameter) => !/^this\s*:/.test(parameter));
  const at = own === -1 ? parameters.length : own;
  const moved = parameters.slice(at).filter((parameter) => !parameter.startsWith("..."));
  const inAnotherOrder = [
    ...parameters.slice(0, at),
    ...moved.slice(1),
    ...moved.slice(0, 1),
    ...parameters.slice(at + moved.length),
  ];
  return [
    copy("a call first", before(first, 'console.log("enter");')),
    copy("a constant first", before(first, `const ${unused("startedAt")} = Date.now();`)),
    copy(
      "a constant in between",
      before(middle, `const ${unused("extra")} = ${unused("compute")}();`),
    ),
    copy("a parameter first", body.getText(sourceFile), [
      ...parameters.slice(0, at),
      `${unused("context")}: unknown`,
      ...parameters.slice(at),
    ]),
    ...(moved.length > 1
      ? [copy("the parameters in another order", body.getText(sourceFile), inAnotherOrder)]
      : []),
  ];
}

function declaration(name: string, taken: TakenFunction, change?: Change): string {
  // Parameter properties belong to constructors, which are not taken.
  const parameters = (change ?? taken).parameters.join(", ");
  const body = change?.body ?? taken.body.getText(taken.sourceFile);
  return `${taken.isAsync ? "async " : ""}function ${name}(${parameters}) ${body}\n`;
}

/** Compare the two, or `undefined` when the change broke the syntax. */
function judge(taken: TakenFunction, change: Change): Outcome | undefined {
  const [original, changed] = [declaration("original", taken), declaration("changed", taken, change)];
  const report = analyzeWithWasm({
    files: [{ filePath: "/pair.ts", content: `${original}\n${changed}` }],
    modes: ["functions"],
    threshold: DEFAULT_THRESHOLD,
    minLines: DEFAULT_MIN_LINES,
    sizePenalty: true,
    sameFileOnly: false,
    crossFileOnly: false,
    typesOnly: "all",
    allowCrossKind: true,
    includeTypeLiterals: false,
    overlapMinWindow: DEFAULT_OVERLAP_MIN_WINDOW,
    overlapMaxWindow: DEFAULT_OVERLAP_MAX_WINDOW,
    overlapSizeTolerance: DEFAULT_OVERLAP_SIZE_TOLERANCE,
  });
  if (report.skippedFiles.length > 0) {
    return undefined;
  }
  const reported = report.byMode.functions.some(
    ({ left, right }) =>
      [left.symbolName, right.symbolName].sort().join(" ") === "changed original",
  );
  const [before, after] = [original.split("\n"), changed.split("\n")];
  return {
    kind: change.kind,
    label: change.label,
    place: taken.place,
    isLong: taken.isLong,
    reported,
    difference: [
      ...before.slice(1).filter((line) => !after.includes(line)).map((line) => `- ${line.trim()}`),
      ...after.slice(1).filter((line) => !before.includes(line)).map((line) => `+ ${line.trim()}`),
    ],
  };
}

function toMarkdown(outcomes: Outcome[], version: string, listWrong: boolean): string {
  const share = (of: Outcome[]): string => {
    const reported = of.filter((outcome) => outcome.reported).length;
    return of.length === 0 ? "n/a" : `${((100 * reported) / of.length).toFixed(1)}%`;
  };
  const row = (name: string, of: Outcome[]): string => {
    const [short, long] = [false, true].map((isLong) =>
      share(of.filter((outcome) => outcome.isLong === isLong)),
    );
    return `| ${name} | ${of.length} | ${share(of)} | ${short} | ${long} |`;
  };
  const lengths = [
    `${MIN_BODY_LINES}–${LONG_BODY_LINES - 1} lines`,
    `${LONG_BODY_LINES}–${MAX_BODY_LINES} lines`,
  ].join(" | ");
  const lines = [
    "# Mutation Benchmark",
    "",
    `Engine: v${version}`,
    "",
    `Settings: threshold ${DEFAULT_THRESHOLD} (CLI default), minLines ${DEFAULT_MIN_LINES} (CLI default)`,
  ];
  const sections: [label: Label, title: string, wanted: string][] = [
    ["twin", "Twins: one thing is another", "none should be reported"],
    ["copy", "Copies: one thing more, or in another order", "all should be reported"],
  ];
  for (const [label, title, wanted] of sections) {
    const labeled = outcomes.filter((outcome) => outcome.label === label);
    const kinds = [...new Set(labeled.map((outcome) => outcome.kind))].sort();
    lines.push("", `## ${title}`, "", `| Change (${wanted}) | Pairs | Reported | ${lengths} |`);
    lines.push("| --- | ---: | ---: | ---: | ---: |");
    lines.push(...kinds.map((kind) => row(kind, labeled.filter((outcome) => outcome.kind === kind))));
    lines.push(row("**all**", labeled));
  }
  if (listWrong) {
    lines.push("", "## Not as labeled", "");
    for (const outcome of outcomes) {
      if (outcome.reported !== (outcome.label === "copy")) {
        lines.push(`- ${outcome.kind}, ${outcome.place}`);
        lines.push(...outcome.difference.slice(0, 6).map((line) => `      ${line}`));
      }
    }
  }
  return `${lines.join("\n")}\n`;
}

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    "per-file": { type: "string", default: "3" },
    wrong: { type: "boolean", default: false },
  },
});
const perFile = Number(values["per-file"]);
if (positionals.length === 0 || !Number.isInteger(perFile) || perFile < 1) {
  console.error("Usage: tsx scripts/mutation-benchmark.ts <directory>... [--per-file <n>] [--wrong]");
  process.exit(1);
}

const { version } = createRequire(import.meta.url)("../package.json") as { version: string };
const { files, warnings } = await collectTypeScriptFiles({
  cwd: process.cwd(),
  paths: positionals,
  extensions: ["ts"],
  exclude: ["*.d.ts", "*.test.ts", "*.spec.ts"],
});
if (warnings.length > 0) {
  // A directory that is missing is no smaller sample: the numbers would be
  // of something else than was asked for.
  console.error(warnings.join("\n"));
  process.exit(1);
}
const random = repeatableRandom();
const outcomes: Outcome[] = [];
for (const file of files) {
  const text = await fs.readFile(file, "utf8");
  const sourceFile = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
  const functions = functionsOf(sourceFile, path.relative(process.cwd(), file));
  for (let taken = 0; taken < perFile && functions.length > 0; taken += 1) {
    const [fn] = functions.splice(random(functions.length), 1);
    if (fn) {
      const changes = [...twinsOf(fn, random), ...copiesOf(fn, random)];
      outcomes.push(...changes.flatMap((change) => judge(fn, change) ?? []));
    }
  }
}
process.stdout.write(toMarkdown(outcomes, version, values.wrong));
