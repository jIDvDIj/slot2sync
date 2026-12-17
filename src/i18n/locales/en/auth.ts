export const auth = {
  login: {
    tagline: "Your saves on every device.",
    providerLabel: "Where to keep your saves",
    folderPathLabel: "Folder",
    folderPathPlaceholder: "e.g. D:\\Slot2Sync or \\\\server\\share",
    chooseFolder: "Choose Folder",
    folderPickerTitle: "Choose where Slot2Sync keeps your saves",
    privacyPolicy: "Privacy policy",
    permissionNote: "Slot2Sync only accesses files it creates.",
    continueWith: "Continue with {{provider}}",
    connectFolder: "Connect Folder",
    waitingForBrowser: "Waiting for you to authorize in your browser…",
    connectingFolder: "Connecting to the folder…",
  },
  device: {
    nameLabel: "This device's name",
    namePlaceholder: "e.g. Gaming PC, Laptop",
  },
  account: {
    connected: "Connected",
    disconnect: "Disconnect",
    reauthTitle: "Sign in again to keep syncing",
    reauthBody:
      "{{provider}} no longer accepts the saved sign-in. Syncing is paused until you sign in.",
    signIn: "Sign In",
  },
} as const;
