// Stage the compiled test suites and resolve guide links for the extracted archive.
import { copyFileSync, existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { createRequire } from "node:module";

const { fromMarkdown } = createRequire(new URL("../web/package.json", import.meta.url))("mdast-util-from-markdown");
const [archive, version, messages] = process.argv.slice(2);
const root = process.cwd();

function urlPath(path) {
  return path.split(sep).map(encodeURIComponent).join("/");
}

function destination(guide, page, url) {
  if (/^(?:[a-z][\w+.-]*:|\/|#|\?)/i.test(url) || !url) return url;
  const [, file, suffix] = /^([^?#]+)(.*)$/.exec(url);
  const path = relative(root, resolve(dirname(guide), decodeURIComponent(file)));
  if (path === ".." || path.startsWith(".." + sep) || !existsSync(path)) {
    throw new Error(`Missing link in ${guide}: ${url}`);
  }
  if (existsSync(join(archive, path))) {
    return guide === page ? url : urlPath(relative(dirname(page), path)) + suffix;
  }
  return `https://github.com/mrdavey/pantheon-local/blob/v${version}/${urlPath(path)}${suffix}`;
}

function render(guide, page) {
  let text = readFileSync(guide, "utf8");
  const edits = [];
  function link(token) {
    const url = this.resume();
    const target = destination(guide, page, url);
    if (target !== url) edits.push({ start: token.start.offset, end: token.end.offset, target });
  }
  // The parser gives exact URL spans, including reference definitions. Code
  // examples, link titles, angle brackets and the rest of the guide stay intact.
  fromMarkdown(text, { mdastExtensions: [{ exit: {
    resourceDestinationString: link,
    definitionDestinationString: link,
  } }] });
  for (const edit of edits.sort((a, b) => b.start - a.start)) {
    text = text.slice(0, edit.start) + edit.target + text.slice(edit.end);
  }
  writeFileSync(join(archive, page), text);
}

for (const page of readdirSync(archive, { recursive: true }).filter(path => path.endsWith(".md"))) {
  if (page !== "START-HERE.md") render(page, page);
}
render("docs/getting-started.md", "START-HERE.md");

const artifacts = readFileSync(messages, "utf8").trimEnd().split("\n").map(line => JSON.parse(line))
  .filter(message => message.reason === "compiler-artifact" && message.target.kind.includes("test") && message.executable);
for (const suite of ["e2e", "experiments"]) {
  const matches = artifacts.filter(message => message.target.name === suite);
  if (matches.length !== 1) throw new Error(`Expected one compiled ${suite} test suite, found ${matches.length}`);
  copyFileSync(matches[0].executable, join(archive, "tests", suite));
}
