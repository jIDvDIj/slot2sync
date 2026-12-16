import type { AuthStatus, ProviderKind } from "../types/ipc";
import { connectDropbox, connectGoogleDrive, connectOneDrive } from "./ipc";

export type OAuthProvider = Exclude<ProviderKind, "local_folder">;

export const OAUTH_CONNECT: Record<OAuthProvider, () => Promise<AuthStatus>> = {
  google_drive: connectGoogleDrive,
  dropbox: connectDropbox,
  one_drive: connectOneDrive,
};
