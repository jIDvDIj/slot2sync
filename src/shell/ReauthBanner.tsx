import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Banner } from "../components/ui/Banner";
import { Button } from "../components/ui/Button";
import { useErrorMessage } from "../lib/errors";
import { OAUTH_CONNECT, type OAuthProvider } from "../lib/oauthConnect";
import { providerLabel } from "../lib/providerLabels";
import type { AuthStatus } from "../types/ipc";

interface ReauthBannerProps {
  provider: OAuthProvider;
  onConnected: (status: AuthStatus) => void;
}

export function ReauthBanner({ provider, onConnected }: ReauthBannerProps) {
  const { t } = useTranslation();
  const errorMessage = useErrorMessage();
  const [connecting, setConnecting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const signIn = async () => {
    setConnecting(true);
    setError(null);
    try {
      onConnected(await OAUTH_CONNECT[provider]());
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setConnecting(false);
    }
  };

  return (
    <Banner
      tone="warning"
      title={t("account.reauthTitle")}
      actions={
        <Button variant="prominent" size="small" loading={connecting} onClick={() => void signIn()}>
          {t("account.signIn")}
        </Button>
      }
    >
      <p>{t("account.reauthBody", { provider: providerLabel(provider, t) })}</p>
      {error ? <p>{error}</p> : null}
    </Banner>
  );
}
