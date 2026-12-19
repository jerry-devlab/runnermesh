import {
  MAX_APP_RULES,
  cloneAutoPolicy,
  defaultSimulationInput,
  explainAutoReason,
  resolveUiLocale,
  validateAppRule,
  validateAutoPolicy,
} from './autoPolicy'
import type { AutoPolicyConfig } from './bridge'

function assert(condition: unknown, message: string) {
  if (!condition) throw new Error(message)
}

function sampleAutoPolicy(): AutoPolicyConfig {
  return {
    enhanced_enabled: true,
    protect_debounce_seconds: 3,
    idle_admission_seconds: 300,
    game_exit_cooldown_seconds: 45,
    resume_reverify_seconds: 15,
    evidence_stale_after_seconds: 30,
    battery_policy: {
      block_admission_on_battery: true,
      low_battery_threshold_percent: 30,
      throttle_active_work_on_battery: true,
      allow_manual_force_ci_override: true,
    },
    high_performance_maps_to: 'gaming',
    app_rules: [
      {
        id: 'blender-render',
        executable_name: 'blender.exe',
        category: 'high-performance',
        match_scope: 'any-running',
        enabled: true,
      },
    ],
  }
}

assert(resolveUiLocale('en-US') === 'en', 'en-US resolves to en')
assert(resolveUiLocale('zh-CN') === 'zh', 'zh-CN resolves to zh')
assert(resolveUiLocale(undefined) === 'zh', 'missing locale defaults to zh')

const ok = sampleAutoPolicy()
assert(validateAutoPolicy(ok, 'zh') === null, 'valid auto policy must pass in zh')
assert(validateAutoPolicy(ok, 'en') === null, 'valid auto policy must pass in en')

const cloned = cloneAutoPolicy(ok)
cloned.app_rules[0].enabled = false
assert(ok.app_rules[0].enabled === true, 'cloneAutoPolicy must deep-clone app_rules')

const badDebounce = cloneAutoPolicy(ok)
badDebounce.protect_debounce_seconds = 61
assert(validateAutoPolicy(badDebounce, 'en')?.includes('60'), 'debounce > 60s must be rejected')

const badIdle = cloneAutoPolicy(ok)
badIdle.idle_admission_seconds = 10
assert(validateAutoPolicy(badIdle, 'en')?.includes('30'), 'idle < 30s must be rejected')

const badCooldown = cloneAutoPolicy(ok)
badCooldown.game_exit_cooldown_seconds = 900
assert(validateAutoPolicy(badCooldown, 'en')?.includes('600'), 'cooldown > 600s must be rejected')

const badResume = cloneAutoPolicy(ok)
badResume.resume_reverify_seconds = 2
assert(validateAutoPolicy(badResume, 'en')?.includes('5'), 'resume < 5s must be rejected')

const badStale = cloneAutoPolicy(ok)
badStale.evidence_stale_after_seconds = 500
assert(validateAutoPolicy(badStale, 'en')?.includes('300'), 'stale > 300s must be rejected')

const badBattery = cloneAutoPolicy(ok)
badBattery.battery_policy.low_battery_threshold_percent = 99
assert(validateAutoPolicy(badBattery, 'en')?.includes('95%'), 'low battery > 95% must be rejected')

assert(
  validateAppRule({ id: 'bad id!', executable_name: 'game.exe', category: 'gaming', match_scope: 'foreground-only', enabled: true }, 'en') !== null,
  'invalid rule id characters must be rejected',
)
assert(
  validateAppRule({ id: 'ok-id', executable_name: 'C:\\Games\\game.exe', category: 'gaming', match_scope: 'foreground-only', enabled: true }, 'en') !== null,
  'path separators in executable_name must be rejected',
)
assert(
  validateAppRule({ id: 'ok-id', executable_name: '*game*.exe', category: 'gaming', match_scope: 'foreground-only', enabled: true }, 'en') !== null,
  'wildcards in executable_name must be rejected',
)

const dupRules = cloneAutoPolicy(ok)
dupRules.app_rules.push({
  id: 'BLENDER-RENDER',
  executable_name: 'blender.exe',
  category: 'high-performance',
  match_scope: 'foreground-only',
  enabled: true,
})
assert(validateAutoPolicy(dupRules, 'en')?.toLowerCase().includes('duplicate'), 'case-insensitive duplicate rule ID must be rejected')

const tooMany = cloneAutoPolicy(ok)
tooMany.app_rules = Array.from({ length: MAX_APP_RULES + 1 }, (_, i) => ({
  id: `rule-${i}`,
  executable_name: `app${i}.exe`,
  category: 'productive' as const,
  match_scope: 'foreground-only' as const,
  enabled: true,
}))
assert(validateAutoPolicy(tooMany, 'en')?.includes(String(MAX_APP_RULES)), '>64 rules must be rejected')

assert(explainAutoReason('auto-battery-protection', 'zh').includes('电池'), 'known zh reason translates')
assert(explainAutoReason('auto-battery-protection', 'en').includes('battery'), 'known en reason translates')
assert(explainAutoReason('admission-withdrawn-verified', 'en').includes('withdrawn'), 'admission reason translates')
assert(explainAutoReason('future-unknown-code', 'en') === 'future-unknown-code', 'unknown reason passes through')

const sim = defaultSimulationInput()
assert(sim.user_mode === 'auto' && sim.hard_safety === 'CLEAR' && sim.power_source === 'AC', 'default sim input is sane')

console.log('autoPolicy helper tests passed')
