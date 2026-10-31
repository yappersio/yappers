import { vertex, fragment } from "./shaderPrograms";

let lastDraw = -Infinity;
/** One lazily constructed renderer, owned until its shell/look leaves. */
export class ShaderCanvas {
  readonly canvas = document.createElement("canvas");
  private gl: WebGLRenderingContext | null;
  private program: WebGLProgram | null = null;
  private buffer: WebGLBuffer | null = null;
  private textures: WebGLTexture[] = [];
  private locations: (WebGLUniformLocation | null)[] = [];
  constructor(host: HTMLElement, lost: () => void, signal: AbortSignal) {
    const canvas = this.canvas; canvas.width = canvas.height = 128;
    canvas.className = "hub-dither-canvas"; canvas.hidden = true; host.append(canvas);
    // Leave restoration disabled: the fallback lasts until the shell remounts.
    canvas.addEventListener("webglcontextlost", lost, { signal });
    const gl = this.gl = canvas.getContext("webgl", { antialias: false,
      depth: false, stencil: false, premultipliedAlpha: false });
    if (!gl) return;
    const program = this.program = gl.createProgram()!;
    const sources = [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const;
    for (const [kind, source] of sources) {
      const shader = gl.createShader(kind)!;
      gl.shaderSource(shader, source); gl.compileShader(shader);
      gl.attachShader(program, shader); gl.deleteShader(shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return;
    gl.useProgram(program); this.buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const point = gl.getAttribLocation(program, "point");
    gl.enableVertexAttribArray(point); gl.vertexAttribPointer(point, 2, gl.FLOAT, false, 0, 0);
    this.locations = ["progress", "arrival", "ink", "paper"]
      .map(name => gl.getUniformLocation(program, name));
    for (const [unit, name] of ["before", "after"].entries()) {
      const texture = gl.createTexture()!; this.textures.push(texture);
      gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(gl.TEXTURE_2D, texture);
      for (const key of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER])
        gl.texParameteri(gl.TEXTURE_2D, key, gl.NEAREST);
      for (const key of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T])
        gl.texParameteri(gl.TEXTURE_2D, key, gl.CLAMP_TO_EDGE);
      gl.uniform1i(gl.getUniformLocation(program, name), unit);
    }
    gl.viewport(0, 0, 128, 128);
  }
  ready() { return this.textures.length === 2 && !this.gl!.isContextLost(); }
  upload(images: HTMLCanvasElement[], box: DOMRect, colors: string[], arrival: boolean) {
    const gl = this.gl!;
    Object.assign(this.canvas.style, { left: `${box.x}px`, top: `${box.y}px`,
      width: `${box.width}px`, height: `${box.height}px` });
    try { images.forEach((image, unit) => {
      gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(gl.TEXTURE_2D, this.textures[unit]);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
    }); } catch { return false; } // User images can forbid cross-origin texture upload.
    colors.forEach((color, i) => gl.uniform3fv(this.locations[i + 2],
      [1, 3, 5].map(at => parseInt(color.slice(at, at + 2), 16) / 255)));
    gl.uniform1f(this.locations[1], arrival ? 1 : 0); return true;
  }
  draw(progress: number) {
    if (performance.now() - lastDraw < 1000 / 24) return false;
    const gl = this.gl!; gl.uniform1f(this.locations[0], progress);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4); lastDraw = performance.now(); this.canvas.hidden = false;
    return true;
  }
  hide() { this.canvas.hidden = true; }
  dispose() {
    const gl = this.gl; this.gl = null;
    this.textures.forEach(texture => gl?.deleteTexture(texture)); this.textures = [];
    gl?.deleteBuffer(this.buffer); gl?.deleteProgram(this.program);
    gl?.getExtension("WEBGL_lose_context")?.loseContext(); this.canvas.remove();
  }
}
