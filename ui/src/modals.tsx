import { lazy, Suspense, type ComponentProps, type ComponentType } from "react";

/**
 * Dialogs that most visits never open, loaded the first time one is shown instead of with the app. Each is only rendered
 * while open, so nothing waits for them on start; the first opening takes a small request (nothing shows until it is there).
 */
function later<C extends ComponentType<any>>(load: () => Promise<C>) {
  const L = lazy(() => load().then((c) => ({ default: c })));
  return (p: ComponentProps<C>) => <Suspense fallback={null}><L {...p} /></Suspense>;
}

export const SourceModal = later(() => import("./Viewer.tsx").then((m) => m.SourceModal));
export const AttachmentPreview = later(() => import("./Viewer.tsx").then((m) => m.AttachmentPreview));
export const PickTime = later(() => import("./PickTime.tsx").then((m) => m.PickTime));
export const NcFilePicker = later(() => import("./NcFilePicker.tsx").then((m) => m.NcFilePicker));
export const ToNextcloud = later(() => import("./ToNextcloud.tsx").then((m) => m.ToNextcloud));
export const ShareFolder = later(() => import("./ShareFolder.tsx").then((m) => m.ShareFolder));
export const ShareCalendar = later(() => import("./ShareCalendar.tsx").then((m) => m.ShareCalendar));
export const Help = later(() => import("./Help.tsx").then((m) => m.Help));
export const Scheduled = later(() => import("./Scheduled.tsx").then((m) => m.Scheduled));
export const WaitingReply = later(() => import("./WaitingReply.tsx").then((m) => m.WaitingReply));
export const Palette = later(() => import("./Palette.tsx").then((m) => m.Palette));
export const MakeFilter = later(() => import("./MakeFilter.tsx").then((m) => m.MakeFilter));
