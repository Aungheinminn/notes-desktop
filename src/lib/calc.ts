const EXPRESSION = "0123456789.+-*/%×÷() ";

/**
 * The answer to show for a sum the caret sits just after, as in "3+4=" or "12 × 3 =", or null. The sum must start
 * the line or follow a space, so "abc3+4=" isn't one, and it needs at least one operator.
 */
export function calcResult(line: string, caret: number): string | null {
  if (caret < 2 || caret > line.length || line[caret - 1] !== "=") return null;
  if (caret < line.length && !/\s/.test(line[caret])) return null;
  let start = caret - 1;
  while (start > 0 && EXPRESSION.includes(line[start - 1])) start--;
  // Text glued to the front of the sum: step past it to the next space, if there is one inside the sum.
  if (start > 0 && !/\s/.test(line[start - 1])) {
    const space = line.indexOf(" ", start);
    if (space === -1 || space >= caret - 1) return null;
    start = space + 1;
  }
  const expression = line.slice(start, caret - 1).trim();
  if (!/^[\d(.-]/.test(expression) || !/[+\-*/%×÷]/.test(expression.replace(/^-+/, ""))) return null;
  const value = evaluate(expression);
  return value === null ? null : format(value);
}

/** What a space typed at `caret` should put there instead: the answer, spaced the way the sum is. */
export function calcCompletion(line: string, caret: number): string | null {
  const result = calcResult(line, caret);
  if (result === null) return null;
  return line[caret - 2] === " " ? ` ${result}` : result;
}

/** Twelve significant digits, never in exponent form. */
function format(value: number): string {
  if (value === 0) return "0";
  const [mantissa, exponent] = Math.abs(value).toExponential(11).split("e");
  const digits = mantissa.replace(".", "").replace(/0+$/, "");
  const point = Number(exponent) + 1;
  const text = point <= 0 ? `0.${"0".repeat(-point)}${digits}`
    : point >= digits.length ? digits.padEnd(point, "0")
    : `${digits.slice(0, point)}.${digits.slice(point)}`;
  return value < 0 ? `-${text}` : text;
}

/** +, -, ×, ÷ and brackets in the usual order. % after a number is percent, between two numbers the remainder. */
export function evaluate(expression: string): number | null {
  const s = expression.replaceAll(" ", "").replaceAll("×", "*").replaceAll("÷", "/");
  let i = 0;
  const startsNumber = (c: string | undefined) => c !== undefined && /[\d.(-]/.test(c);
  const fail = (): never => { throw new SyntaxError("not a sum"); };

  const atom = (): number => {
    if (s[i] === "(") {
      i++;
      const v = sum();
      if (s[i++] !== ")") fail();
      return v;
    }
    const digits = /^[\d.]+/.exec(s.slice(i))?.[0] ?? fail();
    i += digits.length;
    const v = Number(digits);
    return Number.isNaN(v) ? fail() : v;
  };
  const percent = (): number => {
    let v = atom();
    while (s[i] === "%" && !startsNumber(s[i + 1])) { i++; v /= 100; }
    return v;
  };
  const unary = (): number => {
    if (s[i] === "-") { i++; return -unary(); }
    if (s[i] === "+") { i++; return unary(); }
    return percent();
  };
  const divisor = (): number => unary() || fail();
  const product = (): number => {
    let v = unary();
    for (;;) {
      if (s[i] === "*") { i++; v *= unary(); }
      else if (s[i] === "/") { i++; v /= divisor(); }
      else if (s[i] === "%" && startsNumber(s[i + 1])) { i++; v %= divisor(); }
      else return v;
    }
  };
  const sum = (): number => {
    let v = product();
    for (;;) {
      if (s[i] === "+") { i++; v += product(); }
      else if (s[i] === "-") { i++; v -= product(); }
      else return v;
    }
  };

  try {
    const v = sum();
    return i === s.length && Number.isFinite(v) ? v : null;
  } catch {
    return null;
  }
}
