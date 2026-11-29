/*! SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * Evaluate fixed expressions or call a function defined in the harness.
 * Pass page inputs as separate CDP arguments so they cannot change the function source.
 * @param {(method: string, params: object) => Promise<any>} call
 * @param {(details: any) => Error} evaluationError
 */
export function browserEvaluator(call, evaluationError) {
  let sequence = 0;
  return async (expression, ...args) => {
    const options = { returnByValue: true, awaitPromise: true };
    const value = result => {
      if (result.exceptionDetails) throw evaluationError(result.exceptionDetails);
      return result.result.value;
    };
    if (typeof expression === "string") {
      if (args.length) throw new TypeError("Browser expressions do not accept arguments; use a function.");
      return value(await call("Runtime.evaluate", { expression, ...options }));
    }
    const objectGroup = `erp-browser-evaluation-${++sequence}`;
    const page = await call("Runtime.evaluate", { expression: "globalThis", objectGroup });
    if (page.exceptionDetails) throw evaluationError(page.exceptionDetails);
    try {
      return value(await call("Runtime.callFunctionOn", {
        objectId: page.result.objectId,
        functionDeclaration: Function.prototype.toString.call(expression),
        arguments: args.map(value => ({ value })),
        ...options,
      }));
    } finally {
      await call("Runtime.releaseObjectGroup", { objectGroup });
    }
  };
}

export function clientButton(label, scope, click = false) {
  const root = scope ? document.querySelector(scope) : document;
  const button = [...(root?.querySelectorAll("button") ?? [])]
    .find(node => node.textContent.trim() === label && !node.disabled);
  if (click && button) button.click();
  return Boolean(button);
}

export function inputReady(selector) {
  return document.querySelector(selector)?.disabled === false;
}

export function fillInput(selector, value) {
  const input = document.querySelector(selector);
  input.focus();
  input.value = value;
  input.dispatchEvent(new Event("change", { bubbles: true }));
}
