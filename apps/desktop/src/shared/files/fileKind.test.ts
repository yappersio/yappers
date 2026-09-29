import { describe, expect, it } from "vitest";

import { detectFileKind, fileExtension, previewBlobType } from "./fileKind";

describe("fileExtension", () => {
  it("is the lower-case last extension, or empty", () => {
    expect(fileExtension("Photo.JPG")).toBe("jpg");
    expect(fileExtension("backup.tar.gz")).toBe("gz");
    expect(fileExtension("README")).toBe("");
    expect(fileExtension(".gitignore")).toBe("");
    expect(fileExtension("weird.na me")).toBe("");
  });

  it("ignores bidi controls a sender hid in the name", () => {
    expect(fileExtension("invoice\u{202e}txt.exe")).toBe("exe");
    expect(fileExtension("photo.p\u{200e}ng")).toBe("png");
  });
});

describe("detectFileKind", () => {
  it("decides by the media type first", () => {
    expect(detectFileKind("a.bin", "image/png")).toMatchObject({ kind: "image", icon: "image" });
    expect(detectFileKind("a.bin", "audio/mpeg")).toMatchObject({ kind: "audio", icon: "audio" });
    expect(detectFileKind("a.bin", "video/mp4")).toMatchObject({ kind: "video", icon: "video" });
    expect(detectFileKind("a.bin", "application/json")).toEqual({
      kind: "code",
      language: "json",
      icon: "code",
    });
    expect(detectFileKind("a.txt", "video/mp4").kind).toBe("video");
  });

  it("ignores media type parameters and case", () => {
    expect(detectFileKind("a.bin", "Text/HTML; charset=utf-8")).toMatchObject({ kind: "code", language: "html" });
  });

  it("falls back to the extension when the type says nothing", () => {
    expect(detectFileKind("main.rs", "application/octet-stream")).toEqual({
      kind: "code",
      language: "rust",
      icon: "code",
    });
    expect(detectFileKind("clip.WEBM", "")).toMatchObject({ kind: "video" });
    expect(detectFileKind("photo.JPG", "application/octet-stream")).toMatchObject({ kind: "image" });
    expect(detectFileKind("song.flac", "application/octet-stream")).toMatchObject({ kind: "audio" });
  });

  it("lets a known code extension refine plain text", () => {
    expect(detectFileKind("main.rs", "text/plain")).toMatchObject({ kind: "code", language: "rust" });
    expect(detectFileKind("script.py", "text/plain")).toMatchObject({ kind: "code", language: "python" });
    expect(detectFileKind("notes.txt", "text/plain")).toEqual({ kind: "text", language: null, icon: "text" });
    expect(detectFileKind("table.csv", "text/csv")).toMatchObject({ kind: "text" });
  });

  it("maps every installed grammar from its usual extension", () => {
    const expected: Record<string, string> = {
      "a.js": "javascript",
      "a.mjs": "javascript",
      "a.ts": "typescript",
      "a.tsx": "tsx",
      "a.jsx": "tsx",
      "a.json": "json",
      "a.html": "html",
      "a.css": "css",
      "a.md": "markdown",
      "a.sh": "bash",
      "a.py": "python",
      "a.rs": "rust",
      "a.go": "go",
      "a.sql": "sql",
      "a.yml": "yaml",
      "a.toml": "toml",
      "a.patch": "diff",
    };
    for (const [name, language] of Object.entries(expected)) {
      expect(detectFileKind(name, "application/octet-stream")).toMatchObject({ kind: "code", language });
    }
  });

  it("shows code without an installed grammar as plain code", () => {
    expect(detectFileKind("Main.java", "application/octet-stream")).toEqual({
      kind: "code",
      language: null,
      icon: "code",
    });
    expect(detectFileKind("Dockerfile", "")).toMatchObject({ kind: "code", language: null });
    expect(detectFileKind("x.c", "text/x-csrc")).toMatchObject({ kind: "code", language: null });
  });

  it("never renders SVG or HTML: both are source text", () => {
    expect(detectFileKind("logo.svg", "image/svg+xml")).toMatchObject({ kind: "code", language: "html" });
    expect(detectFileKind("logo.svg", "application/octet-stream")).toMatchObject({ kind: "code" });
    expect(detectFileKind("page.html", "text/html")).toMatchObject({ kind: "code", language: "html" });
  });

  it("calls a transport-stream TypeScript file TypeScript", () => {
    expect(detectFileKind("index.ts", "video/mp2t")).toMatchObject({ kind: "code", language: "typescript" });
    expect(detectFileKind("stream.m2ts", "video/mp2t")).toMatchObject({ kind: "video" });
  });

  it("gives documents and archives their icons but no preview", () => {
    expect(detectFileKind("a.pdf", "application/pdf")).toEqual({ kind: "other", language: null, icon: "document" });
    expect(detectFileKind("a.docx", "application/octet-stream")).toMatchObject({ kind: "other", icon: "document" });
    expect(detectFileKind("a.zip", "application/zip")).toEqual({ kind: "other", language: null, icon: "archive" });
    expect(detectFileKind("a.tar.gz", "")).toMatchObject({ kind: "other", icon: "archive" });
  });

  it("calls anything unknown other", () => {
    expect(detectFileKind("mystery", "application/octet-stream")).toEqual({
      kind: "other",
      language: null,
      icon: "file",
    });
    expect(detectFileKind("a.xyz", "")).toMatchObject({ kind: "other", icon: "file" });
  });
});

describe("previewBlobType", () => {
  it("keeps a claimed type that belongs to the kind", () => {
    expect(previewBlobType("a.png", "image/png", "image")).toBe("image/png");
    expect(previewBlobType("a.mp3", "audio/mpeg; codecs=x", "audio")).toBe("audio/mpeg");
  });

  it("replaces a claim that does not belong with the extension's type", () => {
    expect(previewBlobType("a.png", "text/html", "image")).toBe("image/png");
    expect(previewBlobType("a.webm", "application/octet-stream", "video")).toBe("video/webm");
    expect(previewBlobType("a.zzz", "text/html", "image")).toBe("application/octet-stream");
  });

  it("never labels SVG as an image", () => {
    expect(previewBlobType("a.png", "image/svg+xml", "image")).toBe("image/png");
  });

  it("has no media type for text, code or other", () => {
    expect(previewBlobType("a.rs", "text/x-rust", "code")).toBe("application/octet-stream");
  });
});
