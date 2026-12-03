import type { ReactNode } from "react";
import { t } from "./i18n";
import { ActivityIndicator, Pressable, StyleSheet, Text, TextInput, View, useColorScheme, type TextInputProps } from "react-native";

/* Piggybank tokens (official palette), light and dark. Contrast meets WCAG AA for body text. */
export const palette = {
  light: { ink: "#13241c", muted: "#4a5c53", paper: "#ffffff", soft: "#eef4f0", line: "#d6e2db", accent: "#1d6e4e", onAccent: "#ffffff", negative: "#a3241c", ground: "#f6f8f6" },
  dark: { ink: "#e8f1ec", muted: "#a9bdb2", paper: "#16211c", soft: "#1f2d26", line: "#2f4038", accent: "#5fcf9a", onAccent: "#0b1a12", negative: "#ff9a91", ground: "#0e1512" },
};
export function useTheme() {
  return palette[useColorScheme() === "dark" ? "dark" : "light"];
}
export function Title({ children, sub }: { children: ReactNode; sub?: string }) {
  const c = useTheme();
  return (
    <View style={s.titleBlock}>
      <Text accessibilityRole="header" style={[s.title, { color: c.ink }]}>
        {children}
      </Text>
      {sub ? <Text style={[s.body, { color: c.muted }]}>{sub}</Text> : null}
    </View>
  );
}
export function Card({ children, label }: { children: ReactNode; label?: string }) {
  const c = useTheme();
  return (
    <View accessibilityLabel={label} style={[s.card, { backgroundColor: c.paper, borderColor: c.line }]}>
      {children}
    </View>
  );
}
export function Line({ children, muted, strong }: { children: ReactNode; muted?: boolean; strong?: boolean }) {
  const c = useTheme();
  return <Text style={[strong ? s.strong : s.body, { color: muted ? c.muted : c.ink }]}>{children}</Text>;
}
export function Button({ label, onPress, disabled, quiet, hint }: { label: string; onPress: () => void; disabled?: boolean; quiet?: boolean; hint?: string }) {
  const c = useTheme();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      accessibilityHint={hint}
      accessibilityState={{ disabled: !!disabled }}
      disabled={disabled}
      onPress={onPress}
      style={({ pressed }) => [
        s.button,
        quiet ? { backgroundColor: "transparent", borderColor: c.accent, borderWidth: 1 } : { backgroundColor: c.accent },
        (disabled || pressed) && { opacity: disabled ? 0.45 : 0.8 },
      ]}
    >
      <Text style={[s.buttonText, { color: quiet ? c.accent : c.onAccent }]}>{label}</Text>
    </Pressable>
  );
}
export function Field({ label, ...props }: { label: string } & TextInputProps) {
  const c = useTheme();
  return (
    <View style={s.field}>
      <Text style={[s.label, { color: c.ink }]}>{label}</Text>
      <TextInput
        accessibilityLabel={label}
        placeholderTextColor={c.muted}
        style={[s.input, { color: c.ink, borderColor: c.line, backgroundColor: c.paper }]}
        {...props}
      />
    </View>
  );
}
export function Choice({ label, options, value, onChange }: { label: string; options: { id: string; text: string }[]; value?: string; onChange: (id: string) => void }) {
  const c = useTheme();
  return (
    <View style={s.field} accessibilityRole="radiogroup" accessibilityLabel={label}>
      <Text style={[s.label, { color: c.ink }]}>{label}</Text>
      {options.map((o) => (
        <Pressable
          key={o.id}
          accessibilityRole="radio"
          accessibilityLabel={o.text}
          accessibilityState={{ checked: value === o.id }}
          onPress={() => onChange(o.id)}
          style={[s.choice, { borderColor: value === o.id ? c.accent : c.line, backgroundColor: value === o.id ? c.soft : c.paper }]}
        >
          <Text style={[s.body, { color: c.ink }]}>{(value === o.id ? "● " : "○ ") + o.text}</Text>
        </Pressable>
      ))}
    </View>
  );
}
export function Banner({ text, tone = "info" }: { text: string; tone?: "info" | "error" }) {
  const c = useTheme();
  return (
    <View accessibilityRole="alert" accessibilityLiveRegion="polite" style={[s.banner, { backgroundColor: c.soft, borderColor: tone === "error" ? c.negative : c.accent }]}>
      <Text style={[s.body, { color: tone === "error" ? c.negative : c.ink }]}>{text}</Text>
    </View>
  );
}
export function Busy({ label }: { label?: string }) {
  const c = useTheme();
  return <ActivityIndicator accessibilityLabel={label ?? t("Loading")} color={c.accent} style={{ margin: 24 }} />;
}
export const s = StyleSheet.create({
  titleBlock: { marginBottom: 12 },
  title: { fontSize: 26, fontWeight: "700", marginBottom: 4 },
  body: { fontSize: 16, lineHeight: 22 },
  strong: { fontSize: 18, fontWeight: "700", lineHeight: 24 },
  label: { fontSize: 15, fontWeight: "600", marginBottom: 6 },
  card: { borderWidth: 1, borderRadius: 14, padding: 16, marginBottom: 12, gap: 6 },
  button: { minHeight: 48, borderRadius: 12, alignItems: "center", justifyContent: "center", paddingHorizontal: 16, marginTop: 8 },
  buttonText: { fontSize: 16, fontWeight: "700" },
  field: { marginBottom: 12 },
  input: { minHeight: 48, borderWidth: 1, borderRadius: 10, paddingHorizontal: 12, fontSize: 16 },
  choice: { minHeight: 48, borderWidth: 1, borderRadius: 10, padding: 12, marginBottom: 6, justifyContent: "center" },
  banner: { borderWidth: 1, borderRadius: 12, padding: 12, marginBottom: 12 },
});
