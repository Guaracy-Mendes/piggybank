import { useEffect, useState } from "react";
import { api, value } from "../api";
import { LOCALE_NAMES, LOCALES, isLocale, t, type Locale } from "../i18n";
import { Banner, Button, Card, Choice, Line, Title } from "../ui";

/* Profile, language and device control. Removing the device revokes the session and wipes every stored credential. */
export function Settings({
  signOut,
  removeDevice,
  locale,
  chooseLocale,
}: {
  signOut: () => void;
  removeDevice: () => void;
  locale: Locale;
  chooseLocale: (locale: Locale) => void;
}) {
  const [profile, setProfile] = useState<{ fullName?: string; email?: string }>();
  const [error, setError] = useState("");
  useEffect(() => {
    api
      .GET("/api/v1/profile")
      .then(value)
      .then((p) => setProfile(p as unknown as { fullName?: string; email?: string }))
      .catch((e: Error) => setError(e.message));
  }, []);
  return (
    <>
      <Title sub={t("Synthetic demonstration · TST has no monetary value.")}>{t("Profile & device")}</Title>
      {error ? <Banner tone="error" text={error} /> : null}
      <Card label={t("Profile")}>
        <Line strong>{profile?.fullName ?? t("Profile")}</Line>
        <Line muted>{profile?.email ?? t("No verified contact yet")}</Line>
      </Card>
      <Card label={t("Language")}>
        <Choice
          label={t("Language")}
          options={LOCALES.map((l) => ({ id: l, text: LOCALE_NAMES[l] }))}
          value={locale}
          onChange={(id) => isLocale(id) && chooseLocale(id)}
        />
      </Card>
      <Card label={t("This device")}>
        <Line>{t("Your sign-in is kept in this device's secure storage only.")}</Line>
        <Button quiet label={t("Sign out")} onPress={signOut} />
        <Button
          label={t("Remove this device")}
          hint={t("Revokes the session and deletes stored credentials and pending requests")}
          onPress={removeDevice}
        />
      </Card>
    </>
  );
}
