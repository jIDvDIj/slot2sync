import type { Localized } from "../types";
import type { auth as AuthEn } from "../en/auth";

export const auth: Localized<typeof AuthEn> = {
  login: {
    tagline: "Seus saves em todos os dispositivos.",
    providerLabel: "Onde guardar seus saves",
    folderPathLabel: "Pasta",
    folderPathPlaceholder: "ex.: D:\\Slot2Sync ou \\\\servidor\\compartilhamento",
    chooseFolder: "Escolher pasta",
    folderPickerTitle: "Escolha onde o Slot2Sync guarda seus saves",
    privacyPolicy: "Política de privacidade",
    permissionNote: "O Slot2Sync só acessa arquivos que ele cria.",
    continueWith: "Continuar com {{provider}}",
    connectFolder: "Conectar pasta",
    waitingForBrowser: "Aguardando sua autorização no navegador…",
    connectingFolder: "Conectando à pasta…",
  },
  device: {
    nameLabel: "Nome deste dispositivo",
    namePlaceholder: "ex.: PC Gamer, Notebook",
  },
  account: {
    connected: "Conectado",
    disconnect: "Desconectar",
    reauthTitle: "Faça login de novo para continuar sincronizando",
    reauthBody:
      "O {{provider}} não aceita mais o login salvo. A sincronização fica parada até você entrar de novo.",
    signIn: "Fazer login",
  },
};
