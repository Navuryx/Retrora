export function waitForLobbyFrame(view, canvas, signal) {
  return new Promise((resolve, reject) => {
    let frame = null;
    let deadline = null;
    const finish = (error, value) => {
      cancelAnimationFrame(frame);
      clearTimeout(deadline);
      document.removeEventListener("visibilitychange", resume);
      signal.removeEventListener("abort", abort);
      if (error) reject(error); else resolve(value);
    };
    const abort = () => finish(signal.reason || new DOMException("Loading cancelled", "AbortError"));
    const draw = () => {
      frame = null;
      if (signal.aborted) { abort(); return; }
      if (document.hidden) return;
      try {
        view.resize();
        const gl = canvas.getContext("webgl2");
        if (!gl || gl.isContextLost()) throw new Error("The lobby graphics connection is unavailable. Please try again.");
        if (!canvas.width || !canvas.height || !canvas.getBoundingClientRect().width || canvas.dataset.animationTime === undefined) {
          frame = requestAnimationFrame(draw);
          return;
        }
        if (canvas.width * canvas.height > 8388608) throw new Error("The lobby frame exceeds its verification limit.");
        const pixels = new Uint8Array(canvas.width * canvas.height * 4);
        gl.readPixels(0, 0, canvas.width, canvas.height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
        if (gl.getError() !== gl.NO_ERROR) throw new Error("The lobby could not draw its first frame. Please try again.");
        let visiblePixels = 0;
        for (let index = 3; index < pixels.length; index += 4) if (pixels[index]) visiblePixels++;
        if (!visiblePixels) throw new Error("The lobby models did not render. Please try again.");
        finish(null, { width: canvas.width, height: canvas.height, visiblePixels });
      } catch (error) { finish(error); }
    };
    const resume = () => {
      cancelAnimationFrame(frame);
      clearTimeout(deadline);
      if (document.hidden) return;
      deadline = setTimeout(() => finish(new Error("The lobby did not finish drawing. Please try again.")), 15000);
      frame = requestAnimationFrame(draw);
    };
    signal.addEventListener("abort", abort, { once: true });
    document.addEventListener("visibilitychange", resume);
    if (signal.aborted) abort(); else resume();
  });
}
