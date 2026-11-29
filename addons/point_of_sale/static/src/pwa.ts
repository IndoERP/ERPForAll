/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
/**
 * Standalone fullscreen & PWA lifecycle helper for POS Web Neon (`point_of_sale` & `pos_restaurant`).
 * - Toggles full-viewport standalone mode (`html[data-pos-standalone="true"]`), hiding ERP chrome
 * - Injects a scoped Web App Manifest (`display: "standalone"`) and mobile web-app meta tags
 * - Captures `beforeinstallprompt` so cashiers can install POS as a standalone desktop/tablet PWA
 * - Provides browser Fullscreen API toggle and guarantees complete cleanup on `dispose()`
 */

interface BeforeInstallPromptEvent extends Event {
  prompt(): Promise<void>;
  readonly userChoice: Promise<{ outcome: "accepted" | "dismissed" }>;
}

export interface PosStandaloneController {
  setStandalone(active: boolean): void;
  isStandalone(): boolean;
  isFullscreen(): boolean;
  toggleFullscreen(): Promise<void>;
  canInstall(): boolean;
  promptInstall(): Promise<boolean>;
  dispose(): void;
}

const activeStandaloneOwners = new Set<symbol>();

function syncStandaloneDom(): void {
  if (typeof document === "undefined") return;
  if (activeStandaloneOwners.size > 0) {
    document.documentElement.dataset["posStandalone"] = "true";
    document.body.dataset["posStandalone"] = "true";
  } else {
    delete document.documentElement.dataset["posStandalone"];
    delete document.body.dataset["posStandalone"];
  }
}

export function createPosStandaloneController(options: {
  readonly appName: string;
  readonly shortName: string;
  readonly onChange?: () => void;
}): PosStandaloneController {
  const ownerId = Symbol(options.shortName);
  let standalone = false;
  let deferredInstall: BeforeInstallPromptEvent | null = null;
  let manifestUrl: string | null = null;
  let manifestLink: HTMLLinkElement | null = null;
  const injectedMetas: HTMLMetaElement[] = [];

  const canUseDom = typeof document !== "undefined" && typeof window !== "undefined";

  if (canUseDom) {
    // Inject PWA manifest + mobile standalone metadata while POS is active
    try {
      const startUrl = typeof location !== "undefined" && location.href ? location.href : "/erp";
      const manifest = {
        name: options.appName,
        short_name: options.shortName,
        start_url: startUrl,
        scope: "/erp",
        display: "standalone",
        background_color: "#0f172a",
        theme_color: "#0f172a",
        icons: [
          {
            src: "/erp/brand/icon.svg",
            sizes: "any",
            type: "image/svg+xml",
            purpose: "any",
          },
        ],
      };
      if (typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
        manifestUrl = URL.createObjectURL(
          new Blob([JSON.stringify(manifest)], { type: "application/manifest+json" }),
        );
        manifestLink = document.createElement("link");
        manifestLink.rel = "manifest";
        manifestLink.href = manifestUrl;
        manifestLink.dataset["posPwa"] = "true";
        document.head.append(manifestLink);
      }

      const addMeta = (name: string, content: string) => {
        const meta = document.createElement("meta");
        meta.name = name;
        meta.content = content;
        meta.dataset["posPwa"] = "true";
        document.head.append(meta);
        injectedMetas.push(meta);
      };
      addMeta("mobile-web-app-capable", "yes");
      addMeta("apple-mobile-web-app-capable", "yes");
      addMeta("apple-mobile-web-app-status-bar-style", "black-translucent");
      addMeta("apple-mobile-web-app-title", options.shortName);
    } catch {
      // Ignore in restricted DOM test environments
    }
  }

  const onBeforeInstall = (event: Event) => {
    event.preventDefault();
    deferredInstall = event as BeforeInstallPromptEvent;
    options.onChange?.();
  };

  const onFullscreenChange = () => {
    options.onChange?.();
  };

  if (canUseDom) {
    window.addEventListener("beforeinstallprompt", onBeforeInstall);
    document.addEventListener("fullscreenchange", onFullscreenChange);
  }

  return {
    setStandalone(active: boolean): void {
      standalone = active;
      if (canUseDom) {
        if (active) activeStandaloneOwners.add(ownerId);
        else activeStandaloneOwners.delete(ownerId);
        syncStandaloneDom();
      }
    },

    isStandalone(): boolean {
      return standalone;
    },

    isFullscreen(): boolean {
      if (!canUseDom) return false;
      return Boolean(document.fullscreenElement);
    },

    async toggleFullscreen(): Promise<void> {
      if (!canUseDom) return;
      try {
        if (document.fullscreenElement) {
          await document.exitFullscreen?.();
        } else {
          await document.documentElement.requestFullscreen?.();
        }
      } catch {
        // Browser may deny fullscreen outside user gesture or in headless mode
      }
      options.onChange?.();
    },

    canInstall(): boolean {
      return deferredInstall !== null;
    },

    async promptInstall(): Promise<boolean> {
      if (!deferredInstall) return false;
      try {
        await deferredInstall.prompt();
        const choice = await deferredInstall.userChoice;
        deferredInstall = null;
        options.onChange?.();
        return choice.outcome === "accepted";
      } catch {
        return false;
      }
    },

    dispose(): void {
      if (canUseDom) {
        activeStandaloneOwners.delete(ownerId);
        syncStandaloneDom();
        window.removeEventListener("beforeinstallprompt", onBeforeInstall);
        document.removeEventListener("fullscreenchange", onFullscreenChange);
        if (activeStandaloneOwners.size === 0 && document.fullscreenElement) {
          void document.exitFullscreen?.().catch(() => {});
        }
        manifestLink?.remove();
        for (const meta of injectedMetas) meta.remove();
        if (manifestUrl && typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
          URL.revokeObjectURL(manifestUrl);
        }
      }
      standalone = false;
      deferredInstall = null;
      manifestLink = null;
      manifestUrl = null;
    },
  };
}
