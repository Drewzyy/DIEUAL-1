import { setLowPower, useLowPower } from "../useVisible";

export function LowPowerSwitch() {
  const on = useLowPower();
  return (
    <label className="switch" title={on ? "Turn low power off" : "Turn low power on"}>
      <input type="checkbox" role="switch" aria-label="Low power when hidden" checked={on} onChange={(e) => setLowPower(e.target.checked)} data-testid="lowpower-switch" />
      <span className="track" aria-hidden="true" />
    </label>
  );
}
