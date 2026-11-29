// SPDX-License-Identifier: MIT OR Apache-2.0
"use strict";

function takeToken() {
  const token = location.hash.slice(1);
  if (location.hash) history.replaceState(history.state, "", location.pathname);
  return /^[0-9a-f]{64}$/.test(token) ? token : "";
}
let token = takeToken();
let lifecycle = new AbortController();

const messages = {
  en: {
    language: "Language", title: "Shared file", uploadTitle: "File request",
    downloadIntro: "Use this link to download the file shared with you.",
    uploadIntro: "Choose the file you want to send in response to this request.",
    choose: "File to upload", uploadHint: "Maximum file size is 16 MiB.",
    download: "Download file", upload: "Upload file", loading: "Checking your file link…",
    downloading: "Preparing the file…", uploading: "Uploading the file…",
    downloaded: "Your download has started.", uploaded: "Your file was uploaded.",
    invalidLink: "This file link is unavailable. Ask the sender for a new link.",
    failed: "The operation could not be completed. Try again.",
    invalid: "The file is invalid for this request. Choose a different file.",
    tooLarge: "Choose a file no larger than 16 MiB.",
    badName: "Choose a file with a name up to 255 bytes, without slashes or control characters.",
  },
  id: {
    language: "Bahasa", title: "Berkas yang dibagikan", uploadTitle: "Permintaan berkas",
    downloadIntro: "Gunakan tautan ini untuk mengunduh berkas yang dibagikan kepada Anda.",
    uploadIntro: "Pilih berkas yang ingin Anda kirim untuk memenuhi permintaan ini.",
    choose: "Berkas yang akan diunggah", uploadHint: "Ukuran berkas maksimum 16 MiB.",
    download: "Unduh berkas", upload: "Unggah berkas", loading: "Memeriksa tautan berkas…",
    downloading: "Menyiapkan berkas…", uploading: "Mengunggah berkas…",
    downloaded: "Pengunduhan berkas dimulai.", uploaded: "Berkas Anda berhasil diunggah.",
    invalidLink: "Tautan berkas ini tidak tersedia. Minta tautan baru kepada pengirim.",
    failed: "Operasi gagal diselesaikan. Coba lagi.",
    invalid: "Berkas ini tidak sesuai untuk permintaan ini. Pilih berkas lain.",
    tooLarge: "Pilih berkas dengan ukuran maksimal 16 MiB.",
    badName: "Pilih berkas dengan nama maksimal 255 byte, tanpa garis miring atau karakter kontrol.",
  },
};

const $ = (id) => document.getElementById(id);
const language = $("language");
const preferred = navigator.languages.find((value) => /^(id|en)(-|$)/i.test(value));
language.value = preferred?.slice(0, 2).toLowerCase() || "en";
const t = (key) => messages[language.value][key];
let pending = false;

function applyLanguage() {
  document.documentElement.lang = language.value;
  for (const element of document.querySelectorAll("[data-label]")) {
    element.textContent = t(element.dataset.label);
  }
  document.title = `${$("title").textContent} · ERPForAll`;
}

function message(id, key) {
  const element = $(id);
  if (key) element.dataset.label = key;
  else delete element.dataset.label;
  element.textContent = key ? t(key) : "";
}

function problem(key) {
  message("status");
  message("error", key);
}

class RequestError extends Error {
  constructor(status) {
    super("File request failed");
    this.status = status;
  }
}

async function post(path, type, body, headers = {}) {
  const response = await fetch(`/erp/shared-file/${path}`, {
    method: "POST", credentials: "omit", cache: "no-store", redirect: "error",
    mode: "same-origin", referrerPolicy: "no-referrer",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": type, ...headers },
    signal: lifecycle.signal,
    body,
  });
  if (!response.ok) throw new RequestError(response.status);
  return response;
}

function failure(error) {
  const key = ({ 403: "invalidLink", 404: "invalidLink", 413: "tooLarge", 422: "invalid" })[error.status];
  problem(key || "failed");
}

function action(name) {
  return post("action", "application/json", JSON.stringify({ action: name }));
}

async function run(button, status, execute) {
  if (pending) return;
  const current = lifecycle;
  pending = true;
  button.disabled = true;
  message("error");
  message("status", status);
  try { await execute(); }
  catch (error) { if (!current.signal.aborted) failure(error); }
  finally {
    if (!current.signal.aborted) {
      pending = false;
      button.disabled = false;
    }
  }
}

async function start() {
  if (!token) return problem("invalidLink");
  const current = lifecycle;
  message("status", "loading");
  try {
    const { purpose } = await (await action("preview")).json();
    if (current.signal.aborted) return;
    if (purpose === "download") {
      message("intro", "downloadIntro");
      $("download-panel").hidden = false;
    } else if (purpose === "upload") {
      message("title", "uploadTitle");
      message("intro", "uploadIntro");
      $("upload-form").hidden = false;
      applyLanguage();
    } else {
      throw new Error("Invalid file link purpose");
    }
    message("status");
  } catch (error) { if (!current.signal.aborted) failure(error); }
}

function downloadName(response) {
  const encoded = /filename\*=UTF-8''([^;]+)/i.exec(response.headers.get("content-disposition") || "")?.[1];
  if (!encoded) return "document";
  try { return decodeURIComponent(encoded).replace(/[\u0000-\u001f\u007f/\\]/g, "_") || "document"; }
  catch { return "document"; }
}

function fileHeader(file, name) {
  const bytes = new TextEncoder().encode(name);
  if (file.size > 16 * 1024 * 1024) return problem("tooLarge");
  if (!bytes.length || bytes.length > 255 || /[\p{Cc}/\\]/u.test(name)) return problem("badName");
  return btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

language.addEventListener("change", applyLanguage);
$("download").addEventListener("click", (event) => run(event.currentTarget, "downloading", async () => {
  const response = await action("download");
  const blob = new Blob([await response.blob()], { type: "application/octet-stream" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = downloadName(response);
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
  message("status", "downloaded");
}));
$("upload-form").addEventListener("submit", (event) => {
  event.preventDefault();
  const file = $("file").files[0];
  if (!file) return;
  const name = fileHeader(file, file.name);
  if (!name) return;
  return run(event.submitter, "uploading", async () => {
    const response = await post("upload", "application/octet-stream", file, { "X-File-Name": name });
    if ((await response.json()).status !== "received") throw new Error("Invalid upload response");
    token = "";
    $("upload-form").reset();
    $("upload-form").hidden = true;
    message("intro");
    message("status", "uploaded");
    $("title").focus();
  });
});
window.addEventListener("hashchange", () => {
  if (!location.hash) return;
  token = takeToken();
  lifecycle.abort();
  lifecycle = new AbortController();
  pending = false;
  $("upload-form").reset();
  $("upload-form").hidden = true;
  $("download-panel").hidden = true;
  for (const button of document.querySelectorAll("button")) button.disabled = false;
  message("title", "title");
  message("intro");
  message("error");
  applyLanguage();
  start();
});
applyLanguage();
start();
