// SPDX-License-Identifier: BUSL-1.1
// Renders each formula it is given with MathJax, as GitHub does, and reports for each its
// error, or the width of its widest line. Reads a JSON array of { display, tex } on standard
// input and writes a JSON array in the same order.
//
// Usage: node math.js MATHJAX_DIR, where MATHJAX_DIR holds node_modules/mathjax-full.

const path = require("path");
const from = (module) =>
  require(path.join(process.argv[2], "node_modules", "mathjax-full", "js", module));

const { mathjax } = from("mathjax.js");
const { TeX } = from("input/tex.js");
const { SVG } = from("output/svg.js");
const { liteAdaptor } = from("adaptors/liteAdaptor.js");
const { RegisterHTMLHandler } = from("handlers/html.js");
from("input/tex/base/BaseConfiguration.js");
from("input/tex/ams/AmsConfiguration.js");

const adaptor = liteAdaptor();
RegisterHTMLHandler(adaptor);
// An error is thrown, not drawn in red, so a formula that fails is found.
const tex = new TeX({
  packages: ["base", "ams"],
  formatError: (_, error) => {
    throw new Error(error.message);
  },
});
const page = mathjax.document("", { InputJax: tex, OutputJax: new SVG({ fontCache: "none" }) });

function width(source, display) {
  const svg = adaptor.firstChild(page.convert(source, { display }));
  return parseFloat(adaptor.getAttribute(svg, "width"));
}

// The lines of a display formula: the rows of its one environment, or the formula itself.
function lines(source) {
  const environment = source.match(/^\s*\\begin\{(\w+\*?)\}([\s\S]*)\\end\{\1\}\s*$/);
  if (!environment) return [source];
  return environment[2]
    .split(/\\\\/)
    .map((row) => row.replace(/&/g, " "))
    .filter((row) => row.trim() !== "");
}

let input = "";
process.stdin.on("data", (chunk) => (input += chunk));
process.stdin.on("end", () => {
  const outcomes = JSON.parse(input).map(({ display, tex: source }) => {
    try {
      width(source, display);
      const widest = display ? Math.max(...lines(source).map((line) => width(line, true))) : 0;
      return { widest_ex: widest };
    } catch (error) {
      return { error: error.message };
    }
  });
  process.stdout.write(JSON.stringify(outcomes));
});
