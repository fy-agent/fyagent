/**
 * Shared vendor metadata single-sourced across the active provider preset files.
 *
 * Only metadata genuinely shared by at least two client preset files belongs here.
 * Each vendor is exported as a named constant so bundlers can tree-shake unused
 * entries and minify references per chunk; `VENDOR_REGISTRY` exposes the full map.
 * Protocol-specific endpoints, model catalogs, default models, and single-client
 * presets stay owned by their respective preset module.
 */
import type { ProviderCategory } from "../types";
import type { PresetFamilyFields } from "./presetFamilies";

/**
 * 预设供应商的视觉主题配置
 */
export interface PresetTheme {
  /** 图标类型：'claude' | 'codex' | 'gemini' | 'generic' */
  icon?: "claude" | "codex" | "gemini" | "generic";
  /** 背景色（选中状态），支持 Tailwind 类名或 hex 颜色 */
  backgroundColor?: string;
  /** 文字色（选中状态），支持 Tailwind 类名或 hex 颜色 */
  textColor?: string;
}

export interface VendorPresetMeta extends PresetFamilyFields {
  readonly name: string;
  readonly nameKey?: string;
  readonly websiteUrl: string;
  readonly apiKeyUrl?: string;
  readonly category?: ProviderCategory;
  readonly icon?: string;
  readonly iconColor?: string;
  readonly theme?: PresetTheme;
}

export const kimiVendor = {
  name: "Kimi",
  websiteUrl: "https://platform.kimi.com/",
  apiKeyUrl: "https://platform.kimi.com/console/api-keys",
  category: "cn_official",
  icon: "kimi",
  iconColor: "#6366F1",
} as const satisfies VendorPresetMeta;
export const kimiGlobalVendor = {
  name: "Kimi Global",
  websiteUrl: "https://platform.kimi.ai",
  apiKeyUrl: "https://platform.kimi.ai/console/api-keys",
  category: "cn_official",
  icon: "kimi",
  iconColor: "#6366F1",
} as const satisfies VendorPresetMeta;
export const kimiForCodingVendor = {
  name: "Kimi For Coding",
  websiteUrl: "https://www.kimi.com/code/",
  apiKeyUrl: "https://platform.kimi.com/console/api-keys",
  category: "cn_official",
  icon: "kimi",
  iconColor: "#6366F1",
} as const satisfies VendorPresetMeta;
export const kimiForCodingGlobalVendor = {
  name: "Kimi For Coding Global",
  websiteUrl: "https://www.kimi.ai/code",
  apiKeyUrl: "https://www.kimi.ai/code",
  category: "cn_official",
  icon: "kimi",
  iconColor: "#6366F1",
} as const satisfies VendorPresetMeta;
export const packyCodeVendor = {
  name: "PackyCode",
  websiteUrl: "https://www.packyapi.ai",
  apiKeyUrl: "https://www.packyapi.ai/register",
  category: "third_party",
  icon: "packycode",
} as const satisfies VendorPresetMeta;
export const zetaApiVendor = {
  name: "ZetaAPI",
  websiteUrl: "https://zetaapi.ai",
  apiKeyUrl: "https://zetaapi.ai/",
  category: "aggregator",
  icon: "zetaapi",
} as const satisfies VendorPresetMeta;
export const apiNebulaVendor = {
  name: "APINebula",
  websiteUrl: "https://apinebula.ai",
  apiKeyUrl: "https://apinebula.ai/VjM74M",
  category: "third_party",
  icon: "apinebula",
} as const satisfies VendorPresetMeta;
export const aiCodeMirrorVendor = {
  name: "AICodeMirror",
  websiteUrl: "https://www.aicodemirror.ai",
  apiKeyUrl: "https://www.aicodemirror.ai/register",
  category: "third_party",
  icon: "aicodemirror",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const patewayAiVendor = {
  name: "PatewayAI",
  websiteUrl: "https://pateway.ai",
  apiKeyUrl: "https://pateway.ai/",
  category: "third_party",
  icon: "pateway",
} as const satisfies VendorPresetMeta;
export const fennoAiVendor = {
  name: "FennoAI",
  websiteUrl: "https://api.fenno.ai",
  apiKeyUrl: "https://api.fenno.ai/register",
  category: "aggregator",
  icon: "fenno",
} as const satisfies VendorPresetMeta;
export const runApiVendor = {
  name: "RunAPI",
  websiteUrl: "https://runapi.co",
  apiKeyUrl: "https://runapi.co/register",
  category: "aggregator",
  icon: "runapi",
} as const satisfies VendorPresetMeta;
export const unity2AiVendor = {
  name: "Unity2.ai",
  websiteUrl: "https://unity2.ai",
  apiKeyUrl: "https://unity2.ai/register",
  category: "aggregator",
  icon: "unity2",
} as const satisfies VendorPresetMeta;
export const shengsuanyunVendor = {
  name: "Shengsuanyun",
  nameKey: "providerForm.presets.shengsuanyun",
  websiteUrl: "https://www.shengsuanyun.com/",
  apiKeyUrl: "https://www.shengsuanyun.com/",
  category: "aggregator",
  icon: "shengsuanyun",
} as const satisfies VendorPresetMeta;
export const aiGoCodeVendor = {
  name: "AIGoCode",
  websiteUrl: "https://aigocode.app",
  apiKeyUrl: "https://aigocode.app",
  category: "third_party",
  icon: "aigocode",
  iconColor: "#5B7FFF",
} as const satisfies VendorPresetMeta;
export const qiniuVendor = {
  name: "Qiniu",
  nameKey: "providerForm.presets.qiniu",
  websiteUrl: "https://s.qiniu.com/nMvAvy",
  apiKeyUrl: "https://s.qiniu.com/nMvAvy",
  category: "aggregator",
  icon: "qiniu",
} as const satisfies VendorPresetMeta;
export const aiCodingVendor = {
  name: "AICoding",
  websiteUrl: "https://aicoding.inc",
  apiKeyUrl: "https://aicoding.inc",
  category: "third_party",
  icon: "aicoding",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const subRouterVendor = {
  name: "SubRouter",
  websiteUrl: "https://subrouter.ai",
  apiKeyUrl: "https://subrouter.ai/register",
  category: "aggregator",
  icon: "subrouter",
} as const satisfies VendorPresetMeta;
export const apikeyFunFluxaVendor = {
  name: "APIKEY.FUN",
  websiteUrl: "https://apikey.fun",
  apiKeyUrl: "https://apikey.fun/register",
  category: "aggregator",
  icon: "fluxa",
} as const satisfies VendorPresetMeta;
export const apikeyFunFanVendor = {
  name: "APIKEY.FUN",
  websiteUrl: "https://apikey.fan",
  apiKeyUrl: "https://apikey.fan/register",
  category: "third_party",
  icon: "apikeyfun",
} as const satisfies VendorPresetMeta;
export const code9527Vendor = {
  name: "9527CODE",
  websiteUrl: "https://9527.codes",
  apiKeyUrl: "https://9527.codes/register",
  category: "aggregator",
  icon: "9527code",
} as const satisfies VendorPresetMeta;
export const code0Vendor = {
  name: "Code0",
  websiteUrl: "https://code0.ai",
  apiKeyUrl: "https://code0.ai/",
  category: "aggregator",
  icon: "code0",
} as const satisfies VendorPresetMeta;
export const teamoRouterVendor = {
  name: "TeamoRouter",
  websiteUrl: "https://teamorouter.com",
  apiKeyUrl: "https://teamorouter.com/",
  category: "aggregator",
  icon: "teamorouter",
} as const satisfies VendorPresetMeta;
export const ppioVendor = {
  name: "PPIO",
  websiteUrl: "https://ppio.com",
  apiKeyUrl: "https://ppio.com/activity/ccswitch",
  category: "aggregator",
  icon: "ppio",
  iconColor: "#2874FF",
} as const satisfies VendorPresetMeta;
export const claudeCnVendor = {
  name: "ClaudeCN",
  websiteUrl: "https://claudecn.top",
  apiKeyUrl: "https://claudecn.ai/register",
  category: "third_party",
  icon: "claudecn",
} as const satisfies VendorPresetMeta;
export const volcengineAgentPlanVendor = {
  name: "火山Agentplan",
  websiteUrl: "https://www.volcengine.com/activity/codingplan",
  apiKeyUrl: "https://www.volcengine.com/activity/codingplan",
  category: "cn_official",
  icon: "huoshan",
  iconColor: "#3370FF",
} as const satisfies VendorPresetMeta;
export const bytePlusVendor = {
  name: "BytePlus",
  websiteUrl: "https://www.byteplus.com/en/product/modelark",
  apiKeyUrl: "https://www.byteplus.com/en/product/modelark",
  category: "cn_official",
  icon: "byteplus",
  iconColor: "#3370FF",
} as const satisfies VendorPresetMeta;
export const volcengineDoubaoVendor = {
  name: "Volcengine Doubao",
  nameKey: "providerForm.presets.doubaoseed",
  websiteUrl: "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey",
  apiKeyUrl: "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey",
  category: "cn_official",
  icon: "doubao",
  iconColor: "#3370FF",
  family: "volcengine",
  planKey: "payg",
} as const satisfies VendorPresetMeta;
export const siliconFlowVendor = {
  name: "SiliconFlow",
  websiteUrl: "https://siliconflow.cn",
  apiKeyUrl: "https://cloud.siliconflow.cn/",
  category: "aggregator",
  icon: "siliconflow",
  iconColor: "#6E29F6",
  family: "siliconflow",
  regionKey: "cn",
} as const satisfies VendorPresetMeta;
export const siliconFlowEnVendor = {
  name: "SiliconFlow en",
  websiteUrl: "https://siliconflow.com",
  apiKeyUrl: "https://cloud.siliconflow.cn/",
  category: "aggregator",
  icon: "siliconflow",
  iconColor: "#000000",
  family: "siliconflow",
  regionKey: "intl",
} as const satisfies VendorPresetMeta;
export const nekoCodeVendor = {
  name: "NekoCode",
  websiteUrl: "https://nekocode.ai",
  apiKeyUrl: "https://nekocode.ai/",
  category: "aggregator",
  icon: "nekocode",
} as const satisfies VendorPresetMeta;
export const a6ApiVendor = {
  name: "A6API",
  websiteUrl: "https://www.a6api.com",
  apiKeyUrl: "https://a6api.com/register",
  category: "aggregator",
  icon: "a6api",
} as const satisfies VendorPresetMeta;
export const atlasCloudVendor = {
  name: "AtlasCloud",
  websiteUrl: "https://www.atlascloud.ai/console/coding-plan",
  apiKeyUrl: "https://www.atlascloud.ai/console/coding-plan",
  category: "aggregator",
  icon: "atlascloud",
} as const satisfies VendorPresetMeta;
export const compshareVendor = {
  name: "Compshare",
  nameKey: "providerForm.presets.ucloud",
  websiteUrl: "https://www.compshare.cn",
  apiKeyUrl: "https://www.compshare.cn/coding-plan",
  category: "aggregator",
  icon: "ucloud",
  iconColor: "#000000",
  family: "compshare",
  planKey: "payg",
} as const satisfies VendorPresetMeta;
export const compshareCodingPlanVendor = {
  name: "Compshare Coding Plan",
  nameKey: "providerForm.presets.ucloudCoding",
  websiteUrl: "https://www.compshare.cn",
  apiKeyUrl: "https://www.compshare.cn/coding-plan",
  category: "aggregator",
  icon: "ucloud",
  iconColor: "#000000",
  family: "compshare",
  planKey: "codingPlan",
} as const satisfies VendorPresetMeta;
export const ccSubVendor = {
  name: "CCSub",
  websiteUrl: "https://www.ccsub.net",
  apiKeyUrl: "https://www.ccsub.net/register",
  category: "aggregator",
  icon: "ccsub",
} as const satisfies VendorPresetMeta;
export const sssAiCodeVendor = {
  name: "SSSAiCode",
  websiteUrl: "https://sssaicodeapi.com",
  apiKeyUrl: "https://sssaicodeapi.com/register",
  category: "third_party",
  icon: "sssaicode",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const soleApiVendor = {
  name: "SoleAPI",
  websiteUrl: "https://soleapi.com",
  apiKeyUrl: "https://soleapi.com/r/ccswitch",
  category: "aggregator",
  icon: "soleapi",
} as const satisfies VendorPresetMeta;
export const micuVendor = {
  name: "Micu",
  websiteUrl: "https://www.micuapi.ai",
  apiKeyUrl: "https://www.micuapi.ai/register",
  category: "third_party",
  icon: "micu",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const rightCodeVendor = {
  name: "RightCode",
  websiteUrl: "https://www.rightapi.ai",
  apiKeyUrl: "https://www.rightapi.ai/register",
  category: "third_party",
  icon: "rc",
  iconColor: "#E96B2C",
} as const satisfies VendorPresetMeta;
export const eTokAiVendor = {
  name: "ETok.ai",
  websiteUrl: "https://etok.ai",
  apiKeyUrl: "https://etok.ai",
  category: "third_party",
  icon: "etok",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const cubenceVendor = {
  name: "Cubence",
  websiteUrl: "https://cubence.com",
  apiKeyUrl: "https://cubence.com/signup",
  category: "third_party",
  icon: "cubence",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const crazyRouterVendor = {
  name: "CrazyRouter",
  websiteUrl: "https://www.crazyrouter.com",
  apiKeyUrl: "https://www.crazyrouter.com/register",
  category: "third_party",
  icon: "crazyrouter",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const dmxApiVendor = {
  name: "DMXAPI",
  websiteUrl: "https://www.dmxapi.cn",
  apiKeyUrl: "https://www.dmxapi.cn",
  category: "aggregator",
  icon: "dmxapi",
} as const satisfies VendorPresetMeta;
export const sudoCodeChatVendor = {
  name: "SudoCode.chat",
  websiteUrl: "https://sudocode.chat",
  apiKeyUrl: "https://sudocode.chat/sign-up",
  category: "third_party",
  icon: "sudocode",
  family: "sudocode",
} as const satisfies VendorPresetMeta;
export const sudoCodeUsVendor = {
  name: "SudoCode.us",
  websiteUrl: "https://sudocode.us",
  apiKeyUrl: "https://sudocode.us",
  category: "third_party",
  icon: "sudocode-us",
  family: "sudocode",
} as const satisfies VendorPresetMeta;
export const amuxVendor = {
  name: "Amux",
  websiteUrl: "https://amux.ai",
  apiKeyUrl: "https://amux.ai",
  category: "aggregator",
  icon: "amux",
} as const satisfies VendorPresetMeta;
export const soshowVendor = {
  name: "Soshow",
  websiteUrl: "https://aimarket.so-show.com",
  apiKeyUrl: "https://aimarket.so-show.com/workbench/access-key",
  category: "aggregator",
  icon: "soshow",
} as const satisfies VendorPresetMeta;
export const deepSeekVendor = {
  name: "DeepSeek",
  websiteUrl: "https://platform.deepseek.com",
  apiKeyUrl: "https://platform.deepseek.com/api_keys",
  category: "cn_official",
  icon: "deepseek",
  iconColor: "#1E88E5",
} as const satisfies VendorPresetMeta;
export const openCodeGoVendor = {
  name: "OpenCode Go",
  websiteUrl: "https://opencode.ai/go",
  apiKeyUrl: "https://opencode.ai/go",
  category: "third_party",
  icon: "opencode",
  iconColor: "#211E1E",
  family: "opencode",
  planKey: "coding",
} as const satisfies VendorPresetMeta;
export const openCodeZenVendor = {
  name: "OpenCode Zen",
  websiteUrl: "https://opencode.ai/zen",
  apiKeyUrl: "https://opencode.ai/auth",
  category: "aggregator",
  icon: "opencode",
  iconColor: "#211E1E",
  family: "opencode",
  planKey: "payg",
} as const satisfies VendorPresetMeta;
export const tencentTokenPlanVendor = {
  name: "Tencent Token Plan",
  websiteUrl: "https://cloud.tencent.com/product/tokenhub",
  apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan",
  category: "cn_official",
  icon: "tencent",
  iconColor: "#0052D9",
  family: "tencent",
  planKey: "tokenPlan",
  regionKey: "cn",
} as const satisfies VendorPresetMeta;
export const tencentTokenPlanIntlVendor = {
  name: "Tencent Token Plan (Intl)",
  websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
  apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan",
  category: "cn_official",
  icon: "tencent",
  iconColor: "#0052D9",
  family: "tencent",
  planKey: "tokenPlan",
  regionKey: "intl",
} as const satisfies VendorPresetMeta;
export const tencentTokenPlanEnterpriseProVendor = {
  name: "Tencent Token Plan Enterprise Pro",
  websiteUrl: "https://cloud.tencent.com/product/tokenhub",
  apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan-e",
  category: "cn_official",
  icon: "tencent",
  iconColor: "#0052D9",
  family: "tencent",
  planKey: "enterprisePro",
  regionKey: "cn",
} as const satisfies VendorPresetMeta;
export const tencentTokenPlanEnterpriseProIntlVendor = {
  name: "Tencent Token Plan Enterprise Pro (Intl)",
  websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
  apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan-e",
  category: "cn_official",
  icon: "tencent",
  iconColor: "#0052D9",
  family: "tencent",
  planKey: "enterprisePro",
  regionKey: "intl",
} as const satisfies VendorPresetMeta;
export const tencentTokenPlanEnterpriseLiteVendor = {
  name: "Tencent Token Plan Enterprise Lite",
  websiteUrl: "https://cloud.tencent.com/product/tokenhub",
  apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan-e",
  category: "cn_official",
  icon: "tencent",
  iconColor: "#0052D9",
  family: "tencent",
  planKey: "enterpriseLite",
  regionKey: "cn",
} as const satisfies VendorPresetMeta;
export const tencentTokenPlanEnterpriseLiteIntlVendor = {
  name: "Tencent Token Plan Enterprise Lite (Intl)",
  websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
  apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan-e",
  category: "cn_official",
  icon: "tencent",
  iconColor: "#0052D9",
  family: "tencent",
  planKey: "enterpriseLite",
  regionKey: "intl",
} as const satisfies VendorPresetMeta;
export const zhipuGlmVendor = {
  name: "Zhipu GLM",
  websiteUrl: "https://open.bigmodel.cn",
  apiKeyUrl: "https://www.bigmodel.cn/claude-code",
  category: "cn_official",
  icon: "zhipu",
  iconColor: "#0F62FE",
  family: "zhipu",
  regionKey: "cn",
} as const satisfies VendorPresetMeta;
export const zhipuGlmEnVendor = {
  name: "Zhipu GLM en",
  websiteUrl: "https://z.ai",
  apiKeyUrl: "https://z.ai/subscribe",
  category: "cn_official",
  icon: "zhipu",
  iconColor: "#0F62FE",
  family: "zhipu",
  regionKey: "intl",
} as const satisfies VendorPresetMeta;
export const baiduQianfanCodingPlanVendor = {
  name: "Baidu Qianfan Coding Plan",
  websiteUrl: "https://cloud.baidu.com/product/qianfan_modelbuilder",
  apiKeyUrl:
    "https://console.bce.baidu.com/qianfan/ais/console/applicationConsole/application",
  category: "cn_official",
  icon: "baidu",
  iconColor: "#2932E1",
  family: "baidu-qianfan",
  planKey: "codingPlan",
} as const satisfies VendorPresetMeta;
export const baiduQianfanTokenPlanVendor = {
  name: "Baidu Qianfan Token Plan",
  websiteUrl: "https://cloud.baidu.com/product/codingplan.html",
  apiKeyUrl: "https://console.bce.baidu.com/qianfan/resource/token-plan",
  category: "cn_official",
  icon: "baidu",
  iconColor: "#2932E1",
  family: "baidu-qianfan",
  planKey: "tokenPlan",
} as const satisfies VendorPresetMeta;
export const qianwenVendor = {
  name: "千问AI平台",
  websiteUrl: "https://platform.qianwenai.com/",
  apiKeyUrl: "https://platform.qianwenai.com/",
  category: "cn_official",
  icon: "qianwenai",
  iconColor: "#624AFF",
} as const satisfies VendorPresetMeta;
export const qianwenCodingPlanVendor = {
  name: "千问AI平台 Coding Plan",
  websiteUrl: "https://bailian.console.aliyun.com",
  category: "cn_official",
  icon: "qianwenai",
  iconColor: "#624AFF",
  family: "qianwen",
  planKey: "codingPlan",
} as const satisfies VendorPresetMeta;
export const qianwenTokenPlanVendor = {
  name: "千问AI平台 Token Plan",
  websiteUrl: "https://platform.qianwenai.com/pricing/token-plan",
  apiKeyUrl: "https://platform.qianwenai.com/",
  category: "cn_official",
  icon: "qianwenai",
  iconColor: "#624AFF",
  family: "qianwen",
  planKey: "tokenPlan",
} as const satisfies VendorPresetMeta;
export const qwenCloudVendor = {
  name: "QwenCloud",
  websiteUrl: "https://home.qwencloud.com/",
  apiKeyUrl: "https://home.qwencloud.com/api-keys",
  category: "cn_official",
  icon: "qwencloud",
  iconColor: "#6336E7",
} as const satisfies VendorPresetMeta;
export const qwenCloudForCodingVendor = {
  name: "QwenCloud For Coding",
  websiteUrl: "https://www.qwencloud.com",
  apiKeyUrl: "https://home.qwencloud.com/api-keys",
  category: "cn_official",
  icon: "qwencloud",
  iconColor: "#6336E7",
  family: "qwencloud",
  planKey: "coding",
} as const satisfies VendorPresetMeta;
export const qwenCloudTokenPlanVendor = {
  name: "QwenCloud Token Plan",
  websiteUrl: "https://www.qwencloud.com/pricing/token-plan",
  apiKeyUrl: "https://home.qwencloud.com/api-keys",
  category: "cn_official",
  icon: "qwencloud",
  iconColor: "#6336E7",
  family: "qwencloud",
  planKey: "tokenPlan",
} as const satisfies VendorPresetMeta;
export const stepFunVendor = {
  name: "StepFun",
  websiteUrl: "https://platform.stepfun.com/step-plan",
  apiKeyUrl: "https://platform.stepfun.com/interface-key",
  category: "cn_official",
  icon: "stepfun",
  iconColor: "#16D6D2",
  family: "stepfun",
  regionKey: "cn",
} as const satisfies VendorPresetMeta;
export const stepFunEnVendor = {
  name: "StepFun en",
  websiteUrl: "https://platform.stepfun.ai/step-plan",
  apiKeyUrl: "https://platform.stepfun.ai/interface-key",
  category: "cn_official",
  icon: "stepfun",
  iconColor: "#16D6D2",
  family: "stepfun",
  regionKey: "intl",
} as const satisfies VendorPresetMeta;
export const modelScopeVendor = {
  name: "ModelScope",
  websiteUrl: "https://modelscope.cn",
  apiKeyUrl: "https://modelscope.cn/my/myaccesstoken",
  category: "aggregator",
  icon: "modelscope",
  iconColor: "#624AFF",
} as const satisfies VendorPresetMeta;
export const katCoderVendor = {
  name: "KAT-Coder",
  websiteUrl: "https://console.streamlake.ai",
  apiKeyUrl: "https://console.streamlake.ai/console/api-key",
  category: "cn_official",
  icon: "catcoder",
} as const satisfies VendorPresetMeta;
export const longcatVendor = {
  name: "Longcat",
  websiteUrl: "https://longcat.chat/platform",
  apiKeyUrl: "https://longcat.chat/platform/api_keys",
  category: "cn_official",
  icon: "longcat",
  iconColor: "#29E154",
} as const satisfies VendorPresetMeta;
export const miniMaxVendor = {
  name: "MiniMax",
  websiteUrl: "https://platform.minimax.cn",
  apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
  category: "cn_official",
  icon: "minimax",
  iconColor: "#FF6B6B",
  theme: {
    backgroundColor: "#f64551",
    textColor: "#FFFFFF",
  },
  family: "minimax",
  regionKey: "cn",
} as const satisfies VendorPresetMeta;
export const miniMaxEnVendor = {
  name: "MiniMax en",
  websiteUrl: "https://platform.minimax.io",
  apiKeyUrl: "https://platform.minimax.io/subscribe/coding-plan",
  category: "cn_official",
  icon: "minimax",
  iconColor: "#FF6B6B",
  theme: {
    backgroundColor: "#f64551",
    textColor: "#FFFFFF",
  },
  family: "minimax",
  regionKey: "intl",
} as const satisfies VendorPresetMeta;
export const baiLingVendor = {
  name: "BaiLing",
  websiteUrl: "https://developer.ant-ling.com/zh-CN/docs/",
  apiKeyUrl: "https://chat.ant-ling.com/open",
  category: "cn_official",
  icon: "bailing",
} as const satisfies VendorPresetMeta;
export const aiHubMixVendor = {
  name: "AiHubMix",
  websiteUrl: "https://aihubmix.com",
  apiKeyUrl: "https://aihubmix.com",
  category: "aggregator",
  icon: "aihubmix",
  iconColor: "#006FFB",
} as const satisfies VendorPresetMeta;
export const cherryInVendor = {
  name: "CherryIN",
  websiteUrl: "https://open.cherryin.ai",
  apiKeyUrl: "https://open.cherryin.ai/console/token",
  category: "aggregator",
  icon: "cherryin",
} as const satisfies VendorPresetMeta;
export const relaxyCodeVendor = {
  name: "RelaxyCode",
  websiteUrl: "https://www.relaxycode.com",
  apiKeyUrl: "https://www.relaxycode.com/register",
  category: "third_party",
  icon: "relaxcode",
} as const satisfies VendorPresetMeta;
export const eFlowCodeVendor = {
  name: "E-FlowCode",
  websiteUrl: "https://e-flowcode.cc",
  apiKeyUrl: "https://e-flowcode.cc",
  category: "third_party",
  icon: "eflowcode",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const openRouterVendor = {
  name: "OpenRouter",
  websiteUrl: "https://openrouter.ai",
  apiKeyUrl: "https://openrouter.ai/keys",
  category: "aggregator",
  icon: "openrouter",
  iconColor: "#6566F1",
} as const satisfies VendorPresetMeta;
export const theRouterVendor = {
  name: "TheRouter",
  websiteUrl: "https://therouter.ai",
  apiKeyUrl: "https://dashboard.therouter.ai",
  category: "aggregator",
  icon: "therouter",
} as const satisfies VendorPresetMeta;
export const novitaAiVendor = {
  name: "Novita AI",
  websiteUrl: "https://novita.ai",
  apiKeyUrl: "https://novita.ai",
  category: "aggregator",
  icon: "novita",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const nvidiaVendor = {
  name: "Nvidia",
  websiteUrl: "https://build.nvidia.com",
  apiKeyUrl: "https://build.nvidia.com/settings/api-keys",
  category: "aggregator",
  icon: "nvidia",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const pipellmVendor = {
  name: "PIPELLM",
  websiteUrl: "https://code.pipellm.ai",
  apiKeyUrl: "https://code.pipellm.ai/login",
  category: "aggregator",
  icon: "pipellm",
} as const satisfies VendorPresetMeta;
export const xiaomiMimoVendor = {
  name: "Xiaomi MiMo",
  websiteUrl: "https://platform.xiaomimimo.com",
  apiKeyUrl: "https://platform.xiaomimimo.com/#/console/api-keys",
  category: "cn_official",
  icon: "xiaomimimo",
  iconColor: "#000000",
  family: "xiaomi-mimo",
  planKey: "payg",
} as const satisfies VendorPresetMeta;
export const xiaomiMimoTokenPlanChinaVendor = {
  name: "Xiaomi MiMo Token Plan (China)",
  websiteUrl: "https://platform.xiaomimimo.com/#/token-plan",
  apiKeyUrl: "https://platform.xiaomimimo.com/#/console/plan-manage",
  category: "cn_official",
  icon: "xiaomimimo",
  iconColor: "#000000",
  family: "xiaomi-mimo",
  planKey: "tokenPlan",
} as const satisfies VendorPresetMeta;
export const jieKouAiVendor = {
  name: "JieKou AI",
  websiteUrl: "https://jiekou.ai/#model-library",
  apiKeyUrl: "https://jiekou.ai/settings/key-management",
  category: "aggregator",
  icon: "jiekou",
  iconColor: "#000000",
} as const satisfies VendorPresetMeta;
export const aiCodeWithVendor = {
  name: "AICodeWith",
  websiteUrl: "https://aicodewith.ai",
  apiKeyUrl: "https://aicodewith.ai/login?tab=register",
  category: "aggregator",
  icon: "aicodewith",
  iconColor: "#3A3B40",
} as const satisfies VendorPresetMeta;
export const commandCodeVendor = {
  name: "Command Code",
  websiteUrl: "https://commandcode.ai",
  apiKeyUrl: "https://commandcode.ai/settings/keys",
  category: "third_party",
  icon: "commandcode",
} as const satisfies VendorPresetMeta;
export const moarkVendor = {
  name: "模力方舟",
  websiteUrl: "https://moark.com",
  apiKeyUrl: "https://moark.com/dashboard/tokens",
  category: "aggregator",
  icon: "moark",
} as const satisfies VendorPresetMeta;
export const fluxaTokenPlanVendor = {
  name: "FluxA Token Plan",
  websiteUrl: "https://agentmarket.fluxapay.xyz/",
  apiKeyUrl: "https://agentmarket.fluxapay.xyz/marketplace/tokenplans",
  category: "aggregator",
  icon: "fluxa",
} as const satisfies VendorPresetMeta;
export const apikeyFunVendor = {
  name: "APIKEY.FUN",
  websiteUrl: "https://apikey.fun",
  apiKeyUrl: "https://apikey.fun/register",
  category: "third_party",
  icon: "apikeyfun",
} as const satisfies VendorPresetMeta;
export const volcengineCodingPlanVendor = {
  name: "火山 Coding Plan",
  websiteUrl: "https://www.volcengine.com/activity/codingplan",
  apiKeyUrl: "https://www.volcengine.com/activity/codingplan",
  category: "cn_official",
  icon: "huoshan",
  iconColor: "#3370FF",
  family: "volcengine",
  planKey: "codingPlan",
} as const satisfies VendorPresetMeta;
export const awsBedrockVendor = {
  name: "AWS Bedrock",
  websiteUrl: "https://aws.amazon.com/bedrock/",
  category: "cloud_provider",
  icon: "aws",
  iconColor: "#FF9900",
} as const satisfies VendorPresetMeta;

export const VENDOR_REGISTRY = {
  kimi: kimiVendor,
  kimiGlobal: kimiGlobalVendor,
  kimiForCoding: kimiForCodingVendor,
  kimiForCodingGlobal: kimiForCodingGlobalVendor,
  packyCode: packyCodeVendor,
  zetaApi: zetaApiVendor,
  apiNebula: apiNebulaVendor,
  aiCodeMirror: aiCodeMirrorVendor,
  patewayAi: patewayAiVendor,
  fennoAi: fennoAiVendor,
  runApi: runApiVendor,
  unity2Ai: unity2AiVendor,
  shengsuanyun: shengsuanyunVendor,
  aiGoCode: aiGoCodeVendor,
  qiniu: qiniuVendor,
  aiCoding: aiCodingVendor,
  subRouter: subRouterVendor,
  apikeyFunFluxa: apikeyFunFluxaVendor,
  apikeyFunFan: apikeyFunFanVendor,
  code9527: code9527Vendor,
  code0: code0Vendor,
  teamoRouter: teamoRouterVendor,
  ppio: ppioVendor,
  claudeCn: claudeCnVendor,
  volcengineAgentPlan: volcengineAgentPlanVendor,
  bytePlus: bytePlusVendor,
  volcengineDoubao: volcengineDoubaoVendor,
  siliconFlow: siliconFlowVendor,
  siliconFlowEn: siliconFlowEnVendor,
  nekoCode: nekoCodeVendor,
  a6Api: a6ApiVendor,
  atlasCloud: atlasCloudVendor,
  compshare: compshareVendor,
  compshareCodingPlan: compshareCodingPlanVendor,
  ccSub: ccSubVendor,
  sssAiCode: sssAiCodeVendor,
  soleApi: soleApiVendor,
  micu: micuVendor,
  rightCode: rightCodeVendor,
  eTokAi: eTokAiVendor,
  cubence: cubenceVendor,
  crazyRouter: crazyRouterVendor,
  dmxApi: dmxApiVendor,
  sudoCodeChat: sudoCodeChatVendor,
  sudoCodeUs: sudoCodeUsVendor,
  amux: amuxVendor,
  soshow: soshowVendor,
  deepSeek: deepSeekVendor,
  openCodeGo: openCodeGoVendor,
  openCodeZen: openCodeZenVendor,
  tencentTokenPlan: tencentTokenPlanVendor,
  tencentTokenPlanIntl: tencentTokenPlanIntlVendor,
  tencentTokenPlanEnterprisePro: tencentTokenPlanEnterpriseProVendor,
  tencentTokenPlanEnterpriseProIntl: tencentTokenPlanEnterpriseProIntlVendor,
  tencentTokenPlanEnterpriseLite: tencentTokenPlanEnterpriseLiteVendor,
  tencentTokenPlanEnterpriseLiteIntl: tencentTokenPlanEnterpriseLiteIntlVendor,
  zhipuGlm: zhipuGlmVendor,
  zhipuGlmEn: zhipuGlmEnVendor,
  baiduQianfanCodingPlan: baiduQianfanCodingPlanVendor,
  baiduQianfanTokenPlan: baiduQianfanTokenPlanVendor,
  qianwen: qianwenVendor,
  qianwenCodingPlan: qianwenCodingPlanVendor,
  qianwenTokenPlan: qianwenTokenPlanVendor,
  qwenCloud: qwenCloudVendor,
  qwenCloudForCoding: qwenCloudForCodingVendor,
  qwenCloudTokenPlan: qwenCloudTokenPlanVendor,
  stepFun: stepFunVendor,
  stepFunEn: stepFunEnVendor,
  modelScope: modelScopeVendor,
  katCoder: katCoderVendor,
  longcat: longcatVendor,
  miniMax: miniMaxVendor,
  miniMaxEn: miniMaxEnVendor,
  baiLing: baiLingVendor,
  aiHubMix: aiHubMixVendor,
  cherryIn: cherryInVendor,
  relaxyCode: relaxyCodeVendor,
  eFlowCode: eFlowCodeVendor,
  openRouter: openRouterVendor,
  theRouter: theRouterVendor,
  novitaAi: novitaAiVendor,
  nvidia: nvidiaVendor,
  pipellm: pipellmVendor,
  xiaomiMimo: xiaomiMimoVendor,
  xiaomiMimoTokenPlanChina: xiaomiMimoTokenPlanChinaVendor,
  jieKouAi: jieKouAiVendor,
  aiCodeWith: aiCodeWithVendor,
  commandCode: commandCodeVendor,
  moark: moarkVendor,
  fluxaTokenPlan: fluxaTokenPlanVendor,
  apikeyFun: apikeyFunVendor,
  volcengineCodingPlan: volcengineCodingPlanVendor,
  awsBedrock: awsBedrockVendor,
} as const satisfies Record<string, VendorPresetMeta>;

export type VendorId = keyof typeof VENDOR_REGISTRY;

/**
 * Returns a shallow copy of a vendor metadata entry with the specified optional
 * keys genuinely omitted (not assigned `undefined`), preserving exact preset
 * object shapes across clients.
 */
export function withoutVendorFields<
  T extends VendorPresetMeta,
  const K extends readonly (keyof T)[],
>(meta: T, ...keys: K): Omit<T, K[number]> {
  const omitted = new Set<PropertyKey>(keys);
  const result: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(meta)) {
    if (!omitted.has(key)) {
      result[key] = value;
    }
  }
  return result as Omit<T, K[number]>;
}
