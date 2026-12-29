// plugins/draw/runtime/app.tsx
import { defineDimoPlugin } from "@dimoai/plugin-sdk";

// plugins/draw/src/components/DrawRoot.tsx
import { useCallback as useCallback6, useEffect as useEffect10, useMemo as useMemo9, useRef as useRef7, useState as useState13 } from "react";

// plugins/draw/shared/contracts.mjs
var ASPECT_RATIOS = Object.freeze([
  "1:1",
  "16:9",
  "4:3",
  "3:4",
  "9:16",
  "3:2",
  "2:3",
  "21:9"
]);
var RESOLUTIONS = Object.freeze(["1K", "2K", "4K"]);
var DEFAULT_DRAW_CONFIG = Object.freeze({
  defaultGenerateProfileId: "",
  defaultGenerateModelId: "",
  defaultEditProfileId: "",
  defaultEditModelId: "",
  defaultUpscaleProfileId: "",
  defaultUpscaleModelId: "",
  maxConcurrency: 3,
  requestTimeoutSec: 120,
  autoSaveSnapshotMs: 1500,
  defaultExportDir: "assets/images",
  providerProfiles: Object.freeze([])
});
var DEFAULT_COMPOSER_PARAMS = Object.freeze({
  profileId: "",
  modelId: "",
  ratio: "16:9",
  resolution: "2K",
  count: 2,
  transparentBg: false,
  lockSeed: false,
  seed: null,
  editStrength: 0.75
});
var DEFAULT_PRIVATE_SKILLS = Object.freeze([
  Object.freeze({
    id: "sk-swiss-grid",
    name: "\u6781\u7B80\u745E\u58EB\u6784\u56FE",
    category: "\u6784\u56FE",
    summary: "\u4E25\u683C\u975E\u5BF9\u79F0\u7F51\u683C\u3001\u5145\u8DB3\u547C\u5438\u7559\u767D\u4E0E\u514B\u5236\u51E0\u4F55\u79E9\u5E8F\u3002",
    tags: Object.freeze(["\u745E\u58EB\u8BBE\u8BA1", "\u7F51\u683C", "\u7559\u767D", "\u6781\u7B80"]),
    rules: [
      "- \u91C7\u7528 12 \u5217\u9690\u5F0F\u745E\u58EB\u56FD\u9645\u4E3B\u4E49\u7F51\u683C\u5BF9\u9F50\u4E3B\u4F53\u4E0E\u89C6\u89C9\u951A\u70B9\uFF0C\u4FDD\u6301\u660E\u786E\u4E3B\u6B21\u5C42\u7EA7\u3002",
      "- \u753B\u5E45\u81F3\u5C11\u4FDD\u7559 35% \u7EAF\u51C0\u8D1F\u7A7A\u95F4\uFF0C\u7981\u6B62\u65E0\u610F\u4E49\u7684\u88C5\u9970\u7EBF\u6761\u3001\u6E10\u53D8\u5149\u6591\u6216\u5806\u780C\u5143\u7D20\u3002",
      "- \u4E3B\u4F53\u8FB9\u7F18\u5229\u843D\u6E05\u6670\uFF0C\u89C6\u89D2\u4F18\u5148\u6B63\u4EA4\u6216\u8F7B\u5FAE 15\xB0 \u5DE5\u4E1A\u8BBE\u8BA1\u4E09\u89C6\u56FE\u89D2\u5EA6\u3002"
    ].join("\n"),
    promptFragment: "Swiss international typographic grid composition, clean geometric balance, generous negative space (35%+), crisp silhouettes, zero decorative clutter",
    builtin: true
  }),
  Object.freeze({
    id: "sk-industrial-grey",
    name: "\u4F4E\u9971\u548C\u5DE5\u4E1A\u7070\u8C03",
    category: "\u8272\u8C03",
    summary: "\u51B7\u9759\u4E2D\u6027\u7070\u9636\u642D\u914D\u5355\u4E00\u514B\u5236\u4E3B\u8272\uFF0C\u675C\u7EDD\u9713\u8679\u8FC7\u66DD\u4E0E\u9AD8\u9971\u548C\u7CD6\u679C\u8272\u3002",
    tags: Object.freeze(["\u4F4E\u9971\u548C", "\u4E2D\u6027\u7070", "\u5DE5\u4E1A\u98CE", "Tahoe"]),
    rules: [
      "- \u6574\u4F53\u8272\u57DF\u9501\u5B9A\u4E2D\u6027\u51B7\u7070\u4E0E\u6696\u77F3\u9636\u68AF\uFF08#F4F4F4 \u81F3 #1B1B1B\uFF09\uFF0C\u9971\u548C\u5EA6\u63A7\u5236\u5728 15% \u4EE5\u4E0B\u3002",
      "- \u5168\u753B\u5E45\u6700\u591A\u5141\u8BB8 1 \u5904\u4F4E\u9971\u548C\u5F3A\u8C03\u8272\uFF08\u5982\u94B4\u84DD\u3001\u9676\u571F\u6A59\u6216\u9F20\u5C3E\u8349\u7EFF\uFF09\uFF0C\u5360\u6BD4\u4E0D\u8D85\u8FC7 8%\u3002",
      "- \u4FDD\u6301\u6697\u90E8\u5C42\u6B21\u901A\u900F\u3001\u9AD8\u5149\u4E0D\u8FC7\u66DD\uFF0C\u5448\u73B0\u54D1\u5149\u9633\u6781\u6C27\u5316\u94DD\u3001\u9676\u74F7\u4E0E\u7EB8\u9762\u89E6\u611F\u3002"
    ].join("\n"),
    promptFragment: "muted industrial neutral grey color palette, restrained tonal gradation from matte off-white to deep charcoal, at most one subtle muted accent (<8%), no neon or oversaturated colors",
    builtin: true
  }),
  Object.freeze({
    id: "sk-three-layer-depth",
    name: "\u4E09\u5C42\u666F\u6DF1\u56FE\u5C42\u5212\u5206",
    category: "\u56FE\u5C42",
    summary: "\u524D\u666F\u906E\u6321\u951A\u70B9\u3001\u4E2D\u666F\u9510\u5229\u6838\u5FC3\u4E3B\u4F53\u3001\u8FDC\u666F\u67D4\u548C\u5927\u6C14\u900F\u89C6\u5206\u79BB\u3002",
    tags: Object.freeze(["\u666F\u6DF1", "\u524D\u666F\u4E2D\u666F\u8FDC\u666F", "\u7A7A\u95F4\u5C42\u6B21"]),
    rules: [
      "- \u4E25\u683C\u533A\u5206\u4E09\u5C42\u7A7A\u95F4\uFF1A\u524D\u666F\uFF08\u8F7B\u5EA6\u67D4\u7126\u7684\u51E0\u4F55\u8FB9\u7F18\u6216\u6750\u8D28\u5207\u9762\uFF09\u3001\u4E2D\u666F\uFF08\u6838\u5FC3\u7126\u70B9\u4E3B\u4F53\uFF0C\u9510\u5EA6\u6700\u9AD8\uFF09\u3001\u8FDC\u666F\uFF08\u4F4E\u5BF9\u6BD4\u5927\u6C14\u9000\u6655\u80CC\u666F\uFF09\u3002",
      "- \u4E09\u5C42\u4E4B\u95F4\u901A\u8FC7\u660E\u5EA6\u5DEE\u4E0E\u5FAE\u5F31\u7A7A\u6C14\u900F\u89C6\u5EFA\u7ACB\u5206\u79BB\u611F\uFF0C\u786E\u4FDD\u4E3B\u4F53\u4E00\u773C\u53EF\u8BFB\u4E14\u6613\u4E8E\u540E\u7EED\u5C40\u90E8\u62A0\u56FE\u6216\u6807\u6CE8\u4FEE\u6539\u3002",
      "- \u907F\u514D\u524D\u666F\u906E\u6321\u4E3B\u4F53\u5173\u952E\u8BC6\u522B\u7279\u5F81\uFF0C\u8FDC\u666F\u4E0D\u51FA\u73B0\u62A2\u593A\u7126\u70B9\u7684\u6742\u4E71\u6587\u5B57\u6216\u9AD8\u9891\u7EB9\u7406\u3002"
    ].join("\n"),
    promptFragment: "distinct three-plane spatial depth separation: subtle soft-focus foreground framing, tack-sharp hero subject in midground, clean low-contrast atmospheric background",
    builtin: true
  }),
  Object.freeze({
    id: "sk-macro-softbox",
    name: "\u5FAE\u8DDD\u67D4\u5149\u7BB1\u5E03\u5149",
    category: "\u5E03\u5149",
    summary: "\u9876\u4FA7\u5927\u578B\u67D4\u5149\u7BB1\u6F2B\u53CD\u5C04\u4E3B\u5149\u3001\u5E73\u6ED1\u6750\u8D28\u9AD8\u5149\u8FC7\u6E21\u4E0E\u5E72\u51C0\u63A5\u89E6\u9634\u5F71\u3002",
    tags: Object.freeze(["\u5F71\u68DA\u5E03\u5149", "\u67D4\u5149\u7BB1", "\u4EA7\u54C1\u6444\u5F71", "\u5FAE\u8DDD"]),
    rules: [
      "- \u4F7F\u7528 45\xB0 \u9876\u4FA7\u5927\u578B\u67D4\u5149\u7BB1\u4F5C\u4E3A\u4E3B\u5149\uFF0C\u8F85\u4EE5\u5BF9\u4FA7\u5FAE\u5F31\u767D\u8272\u53CD\u5149\u677F\u8865\u5149\uFF0C\u5F62\u6210\u5E73\u6ED1\u6E10\u53D8\u7684\u9AD8\u5149\u5E26\u3002",
      "- \u7269\u4F53\u5E95\u90E8\u4FDD\u7559\u7EC6\u817B\u771F\u5B9E\u7684\u63A5\u89E6\u9634\u5F71\uFF08ambient occlusion\uFF09\uFF0C\u65E0\u751F\u786C\u591A\u5411\u91CD\u5F71\u3002",
      "- \u8FD8\u539F\u5FAE\u7C73\u7EA7\u8868\u9762\u808C\u7406\uFF08\u55B7\u7802\u91D1\u5C5E\u3001\u78E8\u7802\u73BB\u7483\u3001\u7EC7\u7269\u7ECF\u7EAC\uFF09\uFF0C\u7B49\u6548 85mm\u2013100mm \u5FAE\u8DDD\u955C\u5934\u65E0\u5E7F\u89D2\u7578\u53D8\u3002"
    ].join("\n"),
    promptFragment: "studio macro softbox lighting, large overhead diffused key light at 45 degrees, gentle white bounce fill, crisp natural contact shadows, realistic micro-surface textures, 90mm macro lens with zero distortion",
    builtin: true
  })
]);
var DEFAULT_TEMPLATES = Object.freeze([
  Object.freeze({
    id: "tpl-product-hero",
    name: "\u4EA7\u54C1\u53D1\u5E03\u4E3B\u89C6\u89C9",
    category: "\u4EA7\u54C1\u89C6\u89C9",
    summary: "\u9002\u5408\u5B98\u7F51 Hero\u3001Release Note \u5C01\u9762\u4E0E\u786C\u4EF6/\u8F6F\u4EF6\u4E3B\u89C6\u89C9\u5C55\u793A\u3002",
    prompt: "\u4E3A {{\u4EA7\u54C1\u540D\u79F0}} \u62CD\u6444\u4E00\u5F20\u9AD8\u7AEF\u4EA7\u54C1\u4E3B\u89C6\u89C9\u6E32\u67D3\u56FE\uFF0C\u4E3B\u4F53\u91C7\u7528 {{\u6838\u5FC3\u6750\u8D28}} \u5DE5\u827A\u7EC6\u8282\uFF0C\u7F6E\u8EAB\u4E8E {{\u80CC\u666F\u6C1B\u56F4}} \u73AF\u5883\u4E2D\uFF0C\u6784\u56FE\u514B\u5236\u5229\u843D\uFF0C\u5177\u5907\u771F\u5B9E\u5F71\u68DA\u8D28\u611F\u3002",
    variables: Object.freeze([
      Object.freeze({
        key: "\u4EA7\u54C1\u540D\u79F0",
        label: "\u4EA7\u54C1\u540D\u79F0",
        placeholder: "\u4F8B\u5982\uFF1A\u6A21\u5757\u5316\u684C\u9762\u58F0\u5361",
        defaultValue: "\u6781\u7B80\u684C\u9762\u63A7\u5236\u5668"
      }),
      Object.freeze({
        key: "\u6838\u5FC3\u6750\u8D28",
        label: "\u6838\u5FC3\u6750\u8D28",
        placeholder: "\u4F8B\u5982\uFF1A\u55B7\u7802\u9633\u6781\u6C27\u5316\u94DD\u4E0E\u78E8\u7802\u73BB\u7483",
        defaultValue: "\u55B7\u7802\u9633\u6781\u6C27\u5316\u94DD\u4E0E\u54D1\u5149\u9676\u74F7"
      }),
      Object.freeze({
        key: "\u80CC\u666F\u6C1B\u56F4",
        label: "\u80CC\u666F\u6C1B\u56F4",
        placeholder: "\u4F8B\u5982\uFF1A\u6D45\u7070\u77F3\u6750\u53F0\u9762\u4E0E\u67D4\u548C\u6F2B\u5C04\u65E5\u5149",
        defaultValue: "\u6D45\u7070\u6781\u7B80\u5EFA\u7B51\u53F0\u9762\u4E0E\u67D4\u5149\u9634\u5F71"
      })
    ]),
    ratio: "16:9",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-swiss-grid", "sk-macro-softbox"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-ui-icon-pack",
    name: "\u6781\u7B80\u684C\u9762\u5E94\u7528\u56FE\u6807",
    category: "\u56FE\u6807\u8D44\u4EA7",
    summary: "\u751F\u6210\u7EDF\u4E00\u900F\u89C6\u3001\u6750\u8D28\u4E0E\u900F\u660E\u5E95\u7684\u9AD8\u6E05 UI / \u63D2\u4EF6\u56FE\u6807\u3002",
    prompt: "\u8BBE\u8BA1\u4E00\u679A\u73B0\u4EE3\u684C\u9762\u7AEF\u5E94\u7528\u56FE\u6807\uFF0C\u6838\u5FC3\u89C6\u89C9\u7B26\u53F7\u4E3A {{\u4E3B\u4F53\u7B26\u53F7}}\uFF0C\u4E3B\u8272\u8C03\u91C7\u7528 {{\u4E3B\u8272\u8C03}}\uFF0C\u8868\u9762\u5448\u73B0 {{\u6750\u8D28\u98CE\u683C}} \u7EC6\u817B\u8D28\u611F\uFF0C\u5C45\u4E2D\u5BF9\u79F0\uFF0C\u8FB9\u7F18\u9510\u5229\u5E72\u51C0\uFF0C\u65E0\u6587\u5B57\u6C34\u5370\u3002",
    variables: Object.freeze([
      Object.freeze({
        key: "\u4E3B\u4F53\u7B26\u53F7",
        label: "\u4E3B\u4F53\u7B26\u53F7",
        placeholder: "\u4F8B\u5982\uFF1A\u7CBE\u5BC6\u673A\u68B0\u5FEB\u95E8\u6216\u6298\u7EB8\u68F1\u955C",
        defaultValue: "\u51E0\u4F55\u753B\u7B14\u4E0E\u5FAE\u8DDD\u53D6\u666F\u6846"
      }),
      Object.freeze({
        key: "\u4E3B\u8272\u8C03",
        label: "\u4E3B\u8272\u8C03",
        placeholder: "\u4F8B\u5982\uFF1A\u77F3\u58A8\u9ED1\u914D\u514B\u5236\u94B4\u84DD",
        defaultValue: "\u77F3\u58A8\u7070\u914D\u73CD\u73E0\u767D\u9AD8\u5149"
      }),
      Object.freeze({
        key: "\u6750\u8D28\u98CE\u683C",
        label: "\u6750\u8D28\u98CE\u683C",
        placeholder: "\u4F8B\u5982\uFF1A\u534A\u54D1\u5149\u78E8\u7802\u6811\u8102\u4E0E\u62C9\u4E1D\u91D1\u5C5E",
        defaultValue: "\u7EC6\u817B\u54D1\u5149\u9676\u74F7\u4E0E\u9633\u6781\u91D1\u5C5E\u5207\u8FB9"
      })
    ]),
    ratio: "1:1",
    resolution: "2K",
    count: 2,
    transparentBg: true,
    skillIds: Object.freeze(["sk-swiss-grid", "sk-industrial-grey"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-editorial-poster",
    name: "\u79D1\u6280\u4E13\u9898\u7AD6\u7248\u6D77\u62A5",
    category: "\u6D77\u62A5\u6392\u7248",
    summary: "\u9762\u5411\u53D1\u5E03\u4F1A\u3001\u6280\u672F\u5206\u4EAB\u4E0E\u4E13\u680F\u5C01\u9762\u7684\u4E09\u5C42\u666F\u6DF1\u7AD6\u7248\u6D77\u62A5\u3002",
    prompt: "\u521B\u4F5C\u4E00\u5F20\u4E3B\u9898\u4E3A\u300C{{\u4E3B\u6807\u9898}}\u300D\u7684\u73B0\u4EE3\u79D1\u6280\u4E13\u9898\u6D77\u62A5\uFF0C\u4EE5 {{\u89C6\u89C9\u9690\u55BB}} \u4F5C\u4E3A\u4E2D\u666F\u6838\u5FC3\u610F\u8C61\uFF0C\u6574\u4F53\u5448\u73B0 {{\u753B\u5E45\u6C1B\u56F4}}\uFF0C\u4E0A\u65B9\u9884\u7559\u7B80\u6D01\u6807\u9898\u7559\u767D\u533A\u57DF\uFF0C\u753B\u9762\u7CBE\u81F4\u4E14\u5C42\u6B21\u5206\u660E\u3002",
    variables: Object.freeze([
      Object.freeze({
        key: "\u4E3B\u6807\u9898",
        label: "\u4E3B\u6807\u9898",
        placeholder: "\u4F8B\u5982\uFF1ADesign Systems 2026",
        defaultValue: "AI Craftsmanship"
      }),
      Object.freeze({
        key: "\u89C6\u89C9\u9690\u55BB",
        label: "\u89C6\u89C9\u9690\u55BB",
        placeholder: "\u4F8B\u5982\uFF1A\u60AC\u6D6E\u7684\u900F\u660E\u5149\u5B66\u68F1\u955C\u9635\u5217",
        defaultValue: "\u7CBE\u5BC6\u60AC\u6D6E\u7684\u5149\u5B66\u73BB\u7483\u4E0E\u91D1\u5C5E\u523B\u5EA6\u5C3A"
      }),
      Object.freeze({
        key: "\u753B\u5E45\u6C1B\u56F4",
        label: "\u753B\u5E45\u6C1B\u56F4",
        placeholder: "\u4F8B\u5982\uFF1A\u9759\u8C27\u6668\u5149\u7F8E\u672F\u9986\u611F",
        defaultValue: "\u51B7\u9759\u9759\u8C27\u7684\u73B0\u4EE3\u5DE5\u4E1A\u5C55\u5385\u5149\u5F71"
      })
    ]),
    ratio: "3:4",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-three-layer-depth", "sk-industrial-grey"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-architecture-daylight",
    name: "\u6781\u7B80\u5EFA\u7B51\u5149\u5F71\u7A7A\u95F4",
    category: "\u5EFA\u7B51\u7A7A\u95F4",
    summary: "\u6E05\u6C34\u6DF7\u51DD\u571F\u4E0E\u81EA\u7136\u659C\u5C04\u65E5\u5149\u7684\u6781\u7B80\u51E0\u4F55\u5EFA\u7B51\u6444\u5F71\u3002",
    prompt: "\u6781\u7B80\u4E3B\u4E49\u73B0\u4EE3\u5EFA\u7B51\u5BA4\u5185\u7A7A\u95F4\u6444\u5F71\uFF0C{{\u5EFA\u7B51\u6750\u8D28}} \u5899\u9762\u4E0E\u67D4\u548C\u7684 {{\u65E5\u5149\u89D2\u5EA6}} \u51E0\u4F55\u6295\u5F71\u4EA4\u9519\uFF0C\u7A7A\u6C14\u611F\u901A\u900F\uFF0C\u5E7F\u89D2\u4E2D\u666F\u6784\u56FE\uFF0C\u9759\u8C27\u514B\u5236\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u5EFA\u7B51\u6750\u8D28", label: "\u5EFA\u7B51\u6750\u8D28", placeholder: "\u6E05\u6C34\u6DF7\u51DD\u571F\u4E0E\u6E29\u6DA6\u767D\u6A61\u6728", defaultValue: "\u6E05\u6C34\u6DF7\u51DD\u571F\u4E0E\u6D45\u7C73\u8272\u6D1E\u77F3" }),
      Object.freeze({ key: "\u65E5\u5149\u89D2\u5EA6", label: "\u65E5\u5149\u89D2\u5EA6", placeholder: "\u5348\u540E\u659C\u5C04\u767E\u53F6\u5149\u675F", defaultValue: "\u6E05\u6668 35\xB0 \u659C\u5C04\u81EA\u7136\u5929\u5149" })
    ]),
    ratio: "4:3",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-swiss-grid", "sk-three-layer-depth"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-botanical-ceramic",
    name: "\u4F98\u5BC2\u9676\u5668\u4E0E\u690D\u7269\u9759\u7269",
    category: "\u9759\u7269\u6444\u5F71",
    summary: "\u6696\u8C03\u9676\u571F\u5668\u76BF\u4E0E\u67AF\u679D\u7EFF\u53F6\u7684\u81EA\u7136\u67D4\u5149\u9759\u7269\u753B\u3002",
    prompt: "\u4F98\u5BC2\u7F8E\u5B66\u9759\u7269\u6444\u5F71\uFF0C\u624B\u5DE5\u7C97\u9676 {{\u5668\u76BF\u9020\u578B}} \u4E2D\u63D2\u6709\u4E00\u679D {{\u690D\u7269\u5143\u7D20}}\uFF0C\u7F6E\u4E8E\u6D45\u4E9A\u9EBB\u7EB9\u7406\u53F0\u9762\uFF0C\u7A97\u8FB9\u6563\u5C04\u67D4\u5149\uFF0C\u7EC6\u817B\u9897\u7C92\u8D28\u611F\u4E0E\u514B\u5236\u4F4E\u9971\u548C\u6696\u7070\u5F71\u8C03\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u5668\u76BF\u9020\u578B", label: "\u5668\u76BF\u9020\u578B", placeholder: "\u54D1\u5149\u7C73\u767D\u5BBD\u53E3\u9676\u74F6", defaultValue: "\u54D1\u5149\u7C73\u7070\u624B\u5DE5\u9676\u74F6" }),
      Object.freeze({ key: "\u690D\u7269\u5143\u7D20", label: "\u690D\u7269\u5143\u7D20", placeholder: "\u4E00\u679D\u94F6\u53F6\u5C24\u52A0\u5229", defaultValue: "\u4E00\u679D\u758F\u6717\u9752\u7EFF\u9A6C\u9189\u6728" })
    ]),
    ratio: "3:4",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-macro-softbox"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-isometric-glass",
    name: "\u7B49\u8DDD\u534A\u900F\u660E\u73BB\u7483\u6A21\u5757",
    category: "3D \u6E32\u67D3",
    summary: "\u9002\u7528\u4E8E SaaS \u529F\u80FD\u4ECB\u7ECD\u4E0E\u67B6\u6784\u793A\u610F\u7684\u78E8\u7802\u73BB\u7483\u7B49\u8DDD 3D \u6E32\u67D3\u3002",
    prompt: "\u73B0\u4EE3\u79D1\u6280\u4EA7\u54C1 3D \u7B49\u8DDD\u89C6\u56FE\u6E32\u67D3\uFF0C\u60AC\u6D6E\u6392\u5217\u7684\u534A\u900F\u660E\u78E8\u7802\u73BB\u7483\u4E0E\u62C9\u4E1D\u94DD\u6750\u8D28 {{\u529F\u80FD\u6A21\u5757}}\uFF0C\u67D4\u548C\u6F2B\u53CD\u5C04\u5168\u5C40\u5149\u7167\uFF0C\u7EAF\u51C0\u6D45\u767D\u80CC\u666F\uFF0C\u7CBE\u5BC6\u5DE5\u4E1A\u6E32\u67D3\u8D28\u611F\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u529F\u80FD\u6A21\u5757", label: "\u529F\u80FD\u6A21\u5757", placeholder: "\u591A\u5C42\u6570\u636E\u8282\u70B9\u4E0E\u5149\u5B66\u68F1\u955C", defaultValue: "\u591A\u5C42\u6A21\u5757\u5361\u7247\u4E0E\u5149\u5B66\u73BB\u7483\u68F1\u955C" })
    ]),
    ratio: "16:9",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-swiss-grid", "sk-macro-softbox"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-packaging-minimal",
    name: "\u9AD8\u7AEF\u6781\u7B80\u54C1\u724C\u5305\u88C5",
    category: "\u5305\u88C5\u8BBE\u8BA1",
    summary: "\u9999\u6C1B\u3001\u5496\u5561\u4E0E\u62A4\u80A4\u54C1\u7C7B\u7684\u6781\u7B80\u538B\u7EB9\u7EB8\u76D2\u4E0E\u74F6\u8EAB\u9648\u5217\u3002",
    prompt: "\u9AD8\u7AEF\u6781\u7B80\u54C1\u724C\u5305\u88C5\u68DA\u62CD\uFF0C{{\u5305\u88C5\u4E3B\u4F53}} \u91C7\u7528\u7EC6\u817B\u538B\u7EB9\u7279\u79CD\u7EB8\u4E0E\u54D1\u5149\u73BB\u7483\u74F6\u8EAB\uFF0C\u9648\u5217\u4E8E\u6D45\u7070\u77F3\u818F\u51E0\u4F55\u5C55\u53F0\uFF0C\u67D4\u548C\u9876\u4FA7\u67D4\u5149\u7BB1\u5E03\u5149\uFF0C\u9AD8\u7EA7\u7559\u767D\u4E0E\u5E72\u51C0\u6295\u5F71\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u5305\u88C5\u4E3B\u4F53", label: "\u5305\u88C5\u4E3B\u4F53", placeholder: "\u51B7\u8403\u7CBE\u54C1\u5496\u5561\u793C\u76D2\u4E0E\u7425\u73C0\u73BB\u7483\u74F6", defaultValue: "\u6781\u7B80\u9999\u6C1B\u793C\u76D2\u4E0E\u78E8\u7802\u73BB\u7483\u74F6" })
    ]),
    ratio: "4:3",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-macro-softbox", "sk-industrial-grey"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-cyber-reflection",
    name: "\u96E8\u591C\u9713\u8679\u7535\u5F71\u6C1B\u56F4",
    category: "\u7535\u5F71\u5267\u7167",
    summary: "\u96E8\u540E\u6E7F\u6DA6\u8857\u9053\u5012\u5F71\u4E0E\u9752\u6A59\u7535\u5F71\u611F\u6697\u8C03\u5149\u5F71\u3002",
    prompt: "\u7535\u5F71\u5BBD\u94F6\u5E55\u5267\u7167\uFF0C\u96E8\u591C\u90FD\u5E02\u8857\u89D2\uFF0C{{\u753B\u9762\u4E3B\u4F53}} \u7AD9\u5728\u6E7F\u6DA6\u53CD\u5149\u8DEF\u9762\u65C1\uFF0C\u8FDC\u5904\u67D4\u548C\u9752\u84DD\u8272\u4E0E\u6696\u7425\u73C0\u706F\u5149\u5728\u5730\u9762\u5F62\u6210\u7EC6\u817B\u5012\u5F71\uFF0C35mm \u53D8\u5F62\u5BBD\u94F6\u5E55\u955C\u5934\u666F\u6DF1\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u753B\u9762\u4E3B\u4F53", label: "\u753B\u9762\u4E3B\u4F53", placeholder: "\u6491\u7740\u900F\u660E\u96E8\u4F1E\u7684\u80CC\u5F71", defaultValue: "\u590D\u53E4\u672A\u6765\u611F\u6D41\u7EBF\u8F7F\u8DD1" })
    ]),
    ratio: "21:9",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-three-layer-depth"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-ink-landscape",
    name: "\u65B0\u4E2D\u5F0F\u7559\u767D\u6C34\u58A8\u5C71\u5C9A",
    category: "\u4E1C\u65B9\u7F8E\u5B66",
    summary: "\u6DE1\u58A8\u8FDC\u5C71\u3001\u4E91\u96FE\u7559\u767D\u4E0E\u7EC6\u817B\u5BA3\u7EB8\u808C\u7406\u7684\u73B0\u4EE3\u4E1C\u65B9\u610F\u5883\u3002",
    prompt: "\u73B0\u4EE3\u6781\u7B80\u65B0\u4E2D\u5F0F\u6C34\u58A8\u610F\u5883\u753B\uFF0C{{\u5C71\u6C34\u610F\u8C61}} \u9690\u73B0\u4E8E\u5C42\u53E0\u6DE1\u58A8\u4E91\u96FE\u4E4B\u95F4\uFF0C\u5927\u9762\u79EF\u67D4\u548C\u5BA3\u7EB8\u7559\u767D\uFF0C\u58A8\u97F5\u7531\u6D45\u7070\u81F3\u7126\u58A8\u81EA\u7136\u6655\u67D3\uFF0C\u70B9\u7F00\u4E00\u62B9\u514B\u5236\u6731\u7802\u5370\u97F5\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u5C71\u6C34\u610F\u8C61", label: "\u5C71\u6C34\u610F\u8C61", placeholder: "\u8FDC\u5C71\u53E0\u5D82\u4E0E\u4E00\u53F6\u5B64\u821F", defaultValue: "\u6668\u96FE\u91CD\u5CE6\u4E0E\u5B64\u677E\u98DE\u6A90" })
    ]),
    ratio: "16:9",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-three-layer-depth"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-fashion-studio",
    name: "\u6781\u7B80\u65F6\u88C5\u6742\u5FD7\u5927\u7247",
    category: "\u65F6\u5C1A\u5927\u7247",
    summary: "\u7EAF\u8272\u65E0\u7F1D\u80CC\u666F\u7EB8\u4E0E\u96D5\u5851\u611F\u4FA7\u5149\u7684\u6742\u5FD7\u7EA7\u4EBA\u50CF\u68DA\u62CD\u3002",
    prompt: "\u73B0\u4EE3\u9AD8\u7AEF\u65F6\u88C5\u6742\u5FD7\u5F71\u68DA\u5927\u7247\uFF0C\u6A21\u7279\u8EAB\u7740 {{\u670D\u88C5\u5ED3\u5F62}}\uFF0C\u7F6E\u8EAB\u6D45\u6696\u7070\u65E0\u7F1D\u80CC\u666F\u7EB8\u524D\uFF0C\u5E72\u51C0\u5229\u843D\u7684\u96D5\u5851\u611F\u4FA7\u5149\u52FE\u52D2\u9762\u6599\u5782\u5760\u7EB9\u7406\uFF0C\u4E2D\u753B\u5E45\u80F6\u7247\u67D4\u548C\u8D28\u611F\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u670D\u88C5\u5ED3\u5F62", label: "\u670D\u88C5\u5ED3\u5F62", placeholder: "\u70AD\u7070\u8272\u5ED3\u5F62\u7F8A\u6BDB\u5927\u8863", defaultValue: "\u8C61\u7259\u767D\u6781\u7B80\u526A\u88C1\u98CE\u8863" })
    ]),
    ratio: "3:4",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-industrial-grey"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-food-overhead",
    name: "\u6742\u5FD7\u4FEF\u62CD\u6599\u7406\u7F8E\u5B66",
    category: "\u7F8E\u98DF\u6444\u5F71",
    summary: "\u81EA\u7136\u6668\u5149\u4E0B\u7684\u6781\u7B80\u9910\u684C\u4FEF\u62CD\u4E0E\u514B\u5236\u6446\u76D8\u6784\u56FE\u3002",
    prompt: "\u9AD8\u7EA7\u751F\u6D3B\u6742\u5FD7\u7F8E\u98DF\u4FEF\u62CD\uFF0C\u624B\u5DE5\u54D1\u5149\u91C9\u9762\u9910\u76D8\u4E2D\u7CBE\u81F4\u76DB\u653E {{\u6599\u7406\u540D\u79F0}}\uFF0C\u642D\u914D\u4E9A\u9EBB\u9910\u5DFE\u4E0E\u94F6\u8D28\u9910\u5177\uFF0C\u6D45\u77F3\u6750\u684C\u9762\uFF0C\u6E05\u900F\u81EA\u7136\u7A97\u5149\u4E0E\u67D4\u548C\u9634\u5F71\uFF0C\u8272\u5F69\u771F\u5B9E\u8BF1\u4EBA\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u6599\u7406\u540D\u79F0", label: "\u6599\u7406\u540D\u79F0", placeholder: "\u65E0\u82B1\u679C\u9178\u9762\u5305\u4E0E\u624B\u51B2\u5496\u5561", defaultValue: "\u62B9\u8336\u5DF4\u65AF\u514B\u86CB\u7CD5\u4E0E\u624B\u51B2\u62FF\u94C1" })
    ]),
    ratio: "1:1",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-swiss-grid"]),
    builtin: true
  }),
  Object.freeze({
    id: "tpl-abstract-wave",
    name: "\u4E1D\u7EF8\u6D41\u4F53\u6781\u7B80\u58C1\u7EB8",
    category: "\u62BD\u8C61\u58C1\u7EB8",
    summary: "\u4E1D\u6ED1\u591A\u5C42\u78E8\u7802\u4E1D\u7EF8\u6CE2\u6D6A\uFF0C\u9002\u5408\u684C\u9762\u58C1\u7EB8\u4E0E Keynote \u80CC\u666F\u3002",
    prompt: "\u6781\u7B80\u62BD\u8C61 3D \u4E1D\u7EF8\u6D41\u4F53\u58C1\u7EB8\uFF0C{{\u4E3B\u8272\u7CFB}} \u5C42\u6B21\u67D4\u548C\u8FC7\u6E21\u7684\u534A\u900F\u660E\u78E8\u7802\u66F2\u9762\u6CE2\u6D6A\uFF0C\u7EC6\u817B\u5149\u7EBF\u6298\u5C04\u4E0E\u4E1D\u7ED2\u822C\u5149\u6ED1\u808C\u7406\uFF0C\u5927\u9762\u79EF\u7EAF\u51C0\u7559\u767D\uFF0C4K \u684C\u9762\u7EA7\u7CBE\u81F4\u89C2\u611F\u3002",
    variables: Object.freeze([
      Object.freeze({ key: "\u4E3B\u8272\u7CFB", label: "\u4E3B\u8272\u7CFB", placeholder: "\u96FE\u7070\u4E0E\u51B0\u5DDD\u6D45\u84DD", defaultValue: "\u73CD\u73E0\u767D\u3001\u6D45\u94F6\u7070\u4E0E\u67D4\u548C\u94B4\u84DD" })
    ]),
    ratio: "16:9",
    resolution: "2K",
    count: 2,
    transparentBg: false,
    skillIds: Object.freeze(["sk-industrial-grey"]),
    builtin: true
  })
]);
function clampInt(value, fallback, min, max) {
  const num = Number(value);
  if (!Number.isFinite(num)) return fallback;
  return Math.min(max, Math.max(min, Math.round(num)));
}
function asTrimmedString(value, fallback = "") {
  return typeof value === "string" ? value.trim() : fallback;
}
function normalizeDrawConfig(raw) {
  const source = raw && typeof raw === "object" && !Array.isArray(raw) ? raw : {};
  const defaultExportDir = asTrimmedString(source.defaultExportDir, DEFAULT_DRAW_CONFIG.defaultExportDir) || DEFAULT_DRAW_CONFIG.defaultExportDir;
  const providerProfiles = Array.isArray(source.providerProfiles) ? source.providerProfiles.filter((item) => item && typeof item === "object" && !Array.isArray(item)).map((profile) => ({
    ...profile,
    models: Array.isArray(profile.models) ? profile.models.filter((m) => m && typeof m === "object" && !Array.isArray(m)).map((m) => ({ ...m })) : []
  })) : [];
  return {
    defaultGenerateProfileId: asTrimmedString(source.defaultGenerateProfileId),
    defaultGenerateModelId: asTrimmedString(source.defaultGenerateModelId),
    defaultEditProfileId: asTrimmedString(source.defaultEditProfileId),
    defaultEditModelId: asTrimmedString(source.defaultEditModelId),
    defaultUpscaleProfileId: asTrimmedString(source.defaultUpscaleProfileId),
    defaultUpscaleModelId: asTrimmedString(source.defaultUpscaleModelId),
    maxConcurrency: clampInt(source.maxConcurrency, DEFAULT_DRAW_CONFIG.maxConcurrency, 1, 8),
    requestTimeoutSec: clampInt(
      source.requestTimeoutSec,
      DEFAULT_DRAW_CONFIG.requestTimeoutSec,
      15,
      600
    ),
    autoSaveSnapshotMs: clampInt(
      source.autoSaveSnapshotMs,
      DEFAULT_DRAW_CONFIG.autoSaveSnapshotMs,
      500,
      1e4
    ),
    defaultExportDir,
    providerProfiles
  };
}
function extractSkillTokens(text) {
  if (typeof text !== "string" || text.length === 0) {
    return [];
  }
  const seen = /* @__PURE__ */ new Set();
  const tokens = [];
  const regex = /(?<![A-Za-z0-9_$])\$([\p{L}_][\p{L}\p{N}_-]*)/gu;
  let match;
  while ((match = regex.exec(text)) !== null) {
    const token = match[1];
    if (token && !seen.has(token)) {
      seen.add(token);
      tokens.push(token);
    }
  }
  return tokens;
}
function interpolateTemplatePrompt(template, vars = {}) {
  const source = typeof template === "string" ? template : template && typeof template === "object" && typeof template.prompt === "string" ? template.prompt : "";
  if (!source) return "";
  const map = vars && typeof vars === "object" && !Array.isArray(vars) ? vars : {};
  return source.replace(/\{\{\s*([^{}]+?)\s*\}\}/gu, (fullMatch, rawKey) => {
    const key = rawKey.trim();
    if (!Object.prototype.hasOwnProperty.call(map, key)) {
      return fullMatch;
    }
    const val = map[key];
    if (val === void 0 || val === null) {
      return fullMatch;
    }
    return String(val);
  });
}

// plugins/draw/src/i18n.ts
import { useEffect, useState } from "react";
function detectDrawLocale() {
  if (typeof window === "undefined") return "zh";
  try {
    const htmlLang = document.documentElement?.lang || "";
    const stored = window.localStorage?.getItem("i18nextLng") || "";
    const nav = window.navigator?.language || "";
    const candidate = (stored || htmlLang || nav || "zh").toLowerCase();
    return candidate.startsWith("en") ? "en" : "zh";
  } catch {
    return "zh";
  }
}
var MESSAGES = {
  zh: {
    appName: "\u7ED8\u56FE\u5DE5\u574A",
    openStudioCmd: "\u6253\u5F00\u7ED8\u56FE\u5DE5\u574A",
    newRecordCmd: "\u65B0\u5EFA\u7ED8\u753B\u8BB0\u5F55",
    navStudio: "\u753B\u5BA4",
    navRecords: "\u7ED8\u753B\u8BB0\u5F55",
    navGallery: "\u56FE\u7247\u5E93",
    navTemplates: "\u6A21\u677F\u5E93",
    navSkills: "\u6280\u80FD\u5E93",
    navSettings: "\u7ED8\u56FE\u5DE5\u574A\u8BBE\u7F6E",
    settingsTitle: "\u7ED8\u56FE\u5DE5\u574A",
    settingsSubtitle: "\u914D\u7F6E\u4E3B\u6D41\u4E91\u7AEF\u4E0E\u672C\u5730\u751F\u56FE\u6A21\u578B API\uFF0C\u62D6\u62FD\u8C03\u6574\u670D\u52A1\u5546\u6392\u5E8F\uFF08\u9996\u4F4D\u5373\u4E3A\u9ED8\u8BA4\u670D\u52A1\u5546\uFF09\u3002API \u5BC6\u94A5\u7531\u7CFB\u7EDF\u94A5\u5319\u4E32\u52A0\u5BC6\u6258\u7BA1\uFF0C\u7EDD\u4E0D\u843D\u76D8\u660E\u6587\u3002",
    saveAll: "\u4FDD\u5B58\u8BBE\u7F6E",
    saving: "\u4FDD\u5B58\u4E2D\u2026",
    savedOk: "\u5DF2\u4FDD\u5B58\u7ED8\u56FE\u5DE5\u574A\u8BBE\u7F6E",
    providersSection: "\u751F\u56FE\u6A21\u578B\u670D\u52A1\u5546",
    providersSectionDesc: "\u5DF2\u914D\u7F6E {count} \u4E2A\u670D\u52A1\u5546 \xB7 \u62D6\u62FD\u8C03\u6574\u987A\u5E8F\uFF0C\u9996\u4F4D\u5DF2\u542F\u7528\u670D\u52A1\u5546\u5373\u4E3A\u9ED8\u8BA4\u670D\u52A1\u5546\uFF08\u5185\u7F6E {presets} \u79CD\u4E3B\u6D41\u534F\u8BAE\u9884\u8BBE\uFF09\u3002",
    defaultProviderBadge: "\u9ED8\u8BA4",
    dragToReorder: "\u62D6\u62FD\u8C03\u6574\u4F18\u5148\u7EA7",
    noModelEnabledWarn: "\u672A\u542F\u7528\u6A21\u578B\uFF0C\u70B9\u51FB\u7F16\u8F91\u542F\u7528",
    switchProviderTitle: "\u5207\u6362\u751F\u56FE\u6A21\u578B\u670D\u52A1\u5546",
    switchProviderConfirmMsg: "\u4FEE\u6539\u751F\u56FE\u6A21\u578B\u670D\u52A1\u5546\u4F1A\u5C06\u5F53\u524D\u4E0A\u4E0B\u6587\u6E05\u7A7A\uFF0C\u4F46\u4E0D\u4F1A\u5207\u6362\u753B\u5BA4\uFF0C\u662F\u5426\u786E\u8BA4\u5207\u6362",
    switchProviderConfirmBtn: "\u786E\u8BA4\u5207\u6362",
    switchedContextNotice: "\u5207\u6362\u81F3 {name}\uFF0C\u4E0A\u4E0B\u6587\u5DF2\u5237\u65B0",
    noProviderConfigured: "\u672A\u914D\u7F6E\u670D\u52A1\u5546",
    runtimeSection: "\u8FD0\u884C\u4E0E\u5DE5\u7A0B\u4EA4\u4ED8",
    runtimeSectionDesc: "\u63A7\u5236\u6279\u91CF\u7ED8\u56FE\u5E76\u53D1\u5EA6\u3001\u5F02\u6B65\u8F6E\u8BE2\u8D85\u65F6\u4E0E\u5DE5\u4F5C\u533A\u9ED8\u8BA4\u5BFC\u51FA\u8DEF\u5F84\u3002",
    maxConcurrency: "\u5168\u5C40\u6700\u5927\u5E76\u53D1\u6570",
    maxConcurrencyDesc: "\u6279\u91CF\u751F\u56FE\u4E0E\u6279\u91CF\u6539\u56FE\u961F\u5217\u7684\u5E76\u53D1\u8BF7\u6C42\u4E0A\u9650\uFF081\u20138\uFF09",
    requestTimeout: "\u5355\u6B21\u8BF7\u6C42\u8D85\u65F6\uFF08\u79D2\uFF09",
    requestTimeoutDesc: "\u5F02\u6B65\u751F\u56FE\u8F6E\u8BE2\u4E0E 4K \u539F\u56FE\u4E0B\u8F7D\u8D85\u65F6\u9608\u503C\uFF0815\u2013600 \u79D2\uFF09",
    exportDir: "\u9ED8\u8BA4\u5DE5\u4F5C\u533A\u5BFC\u51FA\u76EE\u5F55",
    exportDirDesc: "\u4EA7\u7269\u4E00\u952E\u5BFC\u51FA\u81F3\u5F53\u524D\u9879\u76EE\u65F6\u7684\u9ED8\u8BA4\u76F8\u5BF9\u8DEF\u5F84",
    addProvider: "\u6DFB\u52A0\u670D\u52A1\u5546",
    closePicker: "\u6536\u8D77\u9884\u8BBE",
    emptyProviders: "\u5C1A\u672A\u914D\u7F6E\u751F\u56FE\u670D\u52A1\u5546\u3002\u70B9\u51FB\u53F3\u4E0A\u89D2\u300C\u6DFB\u52A0\u670D\u52A1\u5546\u300D\uFF0C\u53EF\u4ECE 15 \u79CD\u4E3B\u6D41\u4E91\u7AEF\u4E0E\u672C\u5730\u534F\u8BAE\u9884\u8BBE\u4E00\u952E\u521B\u5EFA\u3002",
    testConnection: "\u6D4B\u8BD5\u8FDE\u901A\u6027",
    testing: "\u6D4B\u8BD5\u4E2D\u2026",
    edit: "\u7F16\u8F91",
    collapse: "\u6536\u8D77",
    delete: "\u5220\u9664",
    confirmDelete: "\u786E\u8BA4\u5220\u9664",
    cancel: "\u53D6\u6D88",
    secretConfigured: "\u5DF2\u914D\u7F6E\u5BC6\u94A5",
    secretEnv: "\u73AF\u5883\u53D8\u91CF\u5BC6\u94A5",
    secretLocal: "\u672C\u5730\u514D\u5BC6\u94A5",
    secretMissing: "\u672A\u914D\u7F6E\u5BC6\u94A5",
    modelsEnabled: "\u5DF2\u542F\u7528 {enabled}/{total} \u6A21\u578B",
    profileName: "\u670D\u52A1\u5546\u540D\u79F0",
    baseUrl: "Base URL",
    apiKey: "API Key\uFF08\u52A0\u5BC6\u4FDD\u5B58\u81F3\u7CFB\u7EDF\u94A5\u5319\u4E32\uFF09",
    apiKeyPlaceholderSet: "\u5DF2\u52A0\u5BC6\u4FDD\u5B58\uFF08\u7559\u7A7A\u4FDD\u6301\u4E0D\u53D8\uFF0C\u8F93\u5165\u65B0\u503C\u53EF\u8986\u76D6\uFF09",
    apiKeyPlaceholderEmpty: "\u8F93\u5165 API Key\uFF08\u652F\u6301\u81EA\u52A8\u8BFB\u53D6\u73AF\u5883\u53D8\u91CF\uFF09",
    clearKey: "\u6E05\u9664\u5BC6\u94A5",
    localNoKeyHint: "\u672C\u5730\u63A8\u7406\u5F15\u64CE\u9ED8\u8BA4\u65E0\u9700 API Key\uFF0C\u786E\u4FDD\u672C\u673A\u670D\u52A1\u5DF2\u542F\u52A8\u5373\u53EF\u4F7F\u7528\u3002",
    extraHeaders: "\u81EA\u5B9A\u4E49\u8BF7\u6C42\u5934\uFF08JSON\uFF0C\u53EF\u9009\uFF09",
    comfyTemplate: "ComfyUI Workflow API \u6A21\u677F\uFF08JSON\uFF0C\u53EF\u9009\uFF09",
    modelList: "\u6A21\u578B\u5217\u8868\u4E0E\u80FD\u529B\u77E9\u9635",
    addCustomModel: "\u6DFB\u52A0\u81EA\u5B9A\u4E49\u6A21\u578B",
    customModelId: "\u81EA\u5B9A\u4E49 Model ID",
    customModelLabel: "\u663E\u793A\u540D\u79F0\uFF08\u53EF\u9009\uFF09",
    addModelBtn: "\u6DFB\u52A0\u6A21\u578B",
    validationFailed: "\u8BF7\u5148\u4FEE\u6B63\u4EE5\u4E0B {count} \u9879\u914D\u7F6E\u95EE\u9898\u540E\u518D\u4FDD\u5B58\uFF1A",
    loadingSettings: "\u6B63\u5728\u52A0\u8F7D\u7ED8\u56FE\u5DE5\u574A\u914D\u7F6E\u2026",
    storageSection: "\u672C\u5730\u6570\u636E\u5B58\u50A8",
    storageSectionDesc: "\u539F\u56FE\u3001\u8499\u7248\u4E0E\u79C1\u57DF\u6280\u80FD\u9694\u79BB\u4FDD\u5B58\u5728 ~/.dimo/plugin-data/dimo.draw/\uFF0C\u505C\u7528\u63D2\u4EF6\u4E0D\u4F1A\u81EA\u52A8\u5220\u9664\u3002",
    storageUsage: "\u7F13\u5B58\u4E0E\u539F\u56FE\u5360\u7528",
    clearThumbs: "\u6E05\u7406\u7F29\u7565\u56FE\u7F13\u5B58",
    thumbsCleared: "\u5DF2\u6E05\u7406\u7F29\u7565\u56FE\u7F13\u5B58"
  },
  en: {
    appName: "Draw Studio",
    openStudioCmd: "Open Draw Studio",
    newRecordCmd: "New Drawing Record",
    navStudio: "Studio",
    navRecords: "Records",
    navGallery: "Gallery",
    navTemplates: "Templates",
    navSkills: "Skills",
    navSettings: "Draw Studio Settings",
    settingsTitle: "Draw Studio",
    settingsSubtitle: "Configure mainstream cloud & local image generation APIs and drag to reorder priority (the first enabled provider is default). API keys are stored encrypted in the OS keychain.",
    saveAll: "Save Settings",
    saving: "Saving\u2026",
    savedOk: "Draw Studio settings saved",
    providersSection: "Image Providers",
    providersSectionDesc: "{count} configured \xB7 Drag to reorder priority; the first enabled provider is default ({presets} mainstream presets).",
    defaultProviderBadge: "Default",
    dragToReorder: "Drag to reorder",
    noModelEnabledWarn: "No model enabled",
    switchProviderTitle: "Switch Image Provider",
    switchProviderConfirmMsg: "Switching the image provider will clear the current conversation context without leaving this studio. Continue?",
    switchProviderConfirmBtn: "Switch Provider",
    switchedContextNotice: "Switched to {name}, context refreshed",
    noProviderConfigured: "No provider",
    runtimeSection: "Runtime & Export",
    runtimeSectionDesc: "Control batch concurrency, async polling timeout, and default workspace export folder.",
    maxConcurrency: "Global Max Concurrency",
    maxConcurrencyDesc: "Maximum concurrent requests for batch generation/editing (1\u20138)",
    requestTimeout: "Request Timeout (sec)",
    requestTimeoutDesc: "Timeout for async polling and 4K image download (15\u2013600s)",
    exportDir: "Default Workspace Export Directory",
    exportDirDesc: "Default relative directory when exporting outputs into the workspace",
    addProvider: "Add Provider",
    closePicker: "Hide Presets",
    emptyProviders: 'No image provider configured yet. Click "Add Provider" to pick from 15 mainstream cloud & local presets.',
    testConnection: "Test",
    testing: "Testing\u2026",
    edit: "Edit",
    collapse: "Done",
    delete: "Delete",
    confirmDelete: "Confirm",
    cancel: "Cancel",
    secretConfigured: "Key saved",
    secretEnv: "Env key",
    secretLocal: "Local (no key)",
    secretMissing: "Missing key",
    modelsEnabled: "{enabled}/{total} models enabled",
    profileName: "Provider Name",
    baseUrl: "Base URL",
    apiKey: "API Key (stored encrypted in OS keychain)",
    apiKeyPlaceholderSet: "Stored securely (leave blank to keep, enter new key to replace)",
    apiKeyPlaceholderEmpty: "Enter API Key (or rely on environment variable)",
    clearKey: "Clear Key",
    localNoKeyHint: "Local inference engines require no API key; ensure your local server is running.",
    extraHeaders: "Custom Headers (JSON, optional)",
    comfyTemplate: "ComfyUI Workflow API Template (JSON, optional)",
    modelList: "Models & Capabilities",
    addCustomModel: "Add Custom Model",
    customModelId: "Custom Model ID",
    customModelLabel: "Display Name (optional)",
    addModelBtn: "Add Model",
    validationFailed: "Fix {count} configuration issue(s) before saving:",
    loadingSettings: "Loading Draw Studio settings\u2026",
    storageSection: "Local Storage",
    storageSectionDesc: "Blobs, masks, and private skills live in ~/.dimo/plugin-data/dimo.draw/ and are retained on disable.",
    storageUsage: "Storage Usage",
    clearThumbs: "Clear Thumbnails",
    thumbsCleared: "Thumbnail cache cleared"
  }
};
function tDraw(key, vars, locale = detectDrawLocale()) {
  const dict = MESSAGES[locale] ?? MESSAGES.zh;
  let text = dict[key] ?? MESSAGES.zh[key] ?? key;
  if (vars) {
    for (const [k, v] of Object.entries(vars)) {
      text = text.replaceAll(`{${k}}`, String(v));
    }
  }
  return text;
}
function useDrawI18n() {
  const [locale, setLocale] = useState(() => detectDrawLocale());
  useEffect(() => {
    if (typeof window === "undefined") return;
    const sync = () => setLocale(detectDrawLocale());
    window.addEventListener("storage", sync);
    const observer = typeof MutationObserver !== "undefined" && document.documentElement ? new MutationObserver(sync) : null;
    observer?.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["lang"]
    });
    return () => {
      window.removeEventListener("storage", sync);
      observer?.disconnect();
    };
  }, []);
  const t = (key, vars) => tDraw(key, vars, locale);
  return { locale, t };
}

// plugins/draw/src/components/GalleryView.tsx
import { useMemo, useRef, useState as useState2 } from "react";

// plugins/draw/src/components/Icons.tsx
import { jsx, jsxs } from "react/jsx-runtime";
function SvgIcon({
  size = 14,
  strokeWidth = 1.75,
  className,
  title,
  children
}) {
  return /* @__PURE__ */ jsxs(
    "svg",
    {
      width: size,
      height: size,
      viewBox: "0 0 24 24",
      fill: "none",
      stroke: "currentColor",
      strokeWidth,
      strokeLinecap: "round",
      strokeLinejoin: "round",
      className: className ? `dimo-draw-ic ${className}` : "dimo-draw-ic",
      "aria-hidden": title ? void 0 : true,
      children: [
        title ? /* @__PURE__ */ jsx("title", { children: title }) : null,
        children
      ]
    }
  );
}
function SparklesIcon(props) {
  return /* @__PURE__ */ jsx(SvgIcon, { ...props, children: /* @__PURE__ */ jsx("path", { d: "m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z" }) });
}
function SlidersIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("line", { x1: "4", y1: "21", x2: "4", y2: "14" }),
    /* @__PURE__ */ jsx("line", { x1: "4", y1: "10", x2: "4", y2: "3" }),
    /* @__PURE__ */ jsx("line", { x1: "12", y1: "21", x2: "12", y2: "12" }),
    /* @__PURE__ */ jsx("line", { x1: "12", y1: "8", x2: "12", y2: "3" }),
    /* @__PURE__ */ jsx("line", { x1: "20", y1: "21", x2: "20", y2: "16" }),
    /* @__PURE__ */ jsx("line", { x1: "20", y1: "12", x2: "20", y2: "3" }),
    /* @__PURE__ */ jsx("line", { x1: "1", y1: "14", x2: "7", y2: "14" }),
    /* @__PURE__ */ jsx("line", { x1: "9", y1: "8", x2: "15", y2: "8" }),
    /* @__PURE__ */ jsx("line", { x1: "17", y1: "16", x2: "23", y2: "16" })
  ] });
}
function PlusIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M12 5v14" }),
    /* @__PURE__ */ jsx("path", { d: "M5 12h14" })
  ] });
}
function SendIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M5 12h14" }),
    /* @__PURE__ */ jsx("path", { d: "m13 6 6 6-6 6" })
  ] });
}
function GridIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("rect", { x: "3", y: "3", width: "7", height: "7", rx: "1.5" }),
    /* @__PURE__ */ jsx("rect", { x: "14", y: "3", width: "7", height: "7", rx: "1.5" }),
    /* @__PURE__ */ jsx("rect", { x: "3", y: "14", width: "7", height: "7", rx: "1.5" }),
    /* @__PURE__ */ jsx("rect", { x: "14", y: "14", width: "7", height: "7", rx: "1.5" })
  ] });
}
function ZoomInIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("line", { x1: "12", y1: "5", x2: "12", y2: "19" }),
    /* @__PURE__ */ jsx("line", { x1: "5", y1: "12", x2: "19", y2: "12" })
  ] });
}
function ZoomOutIcon(props) {
  return /* @__PURE__ */ jsx(SvgIcon, { ...props, children: /* @__PURE__ */ jsx("line", { x1: "5", y1: "12", x2: "19", y2: "12" }) });
}
function FitIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M15 3h6v6" }),
    /* @__PURE__ */ jsx("path", { d: "M9 21H3v-6" }),
    /* @__PURE__ */ jsx("path", { d: "M21 3l-7 7" }),
    /* @__PURE__ */ jsx("path", { d: "M3 21l7-7" })
  ] });
}
function CompareIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M12 3v18" }),
    /* @__PURE__ */ jsx("path", { d: "M8 7H5a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h3" }),
    /* @__PURE__ */ jsx("path", { d: "M16 7h3a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2h-3" })
  ] });
}
function BatchCheckIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("polyline", { points: "9 11 12 14 22 4" }),
    /* @__PURE__ */ jsx("path", { d: "M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11" })
  ] });
}
function AnnotateIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M12 20h9" }),
    /* @__PURE__ */ jsx("path", { d: "M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" })
  ] });
}
function StarIcon({ filled, ...props }) {
  return /* @__PURE__ */ jsx(SvgIcon, { ...props, children: /* @__PURE__ */ jsx(
    "polygon",
    {
      points: "12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2",
      fill: filled ? "currentColor" : "none"
    }
  ) });
}
function ExternalIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" }),
    /* @__PURE__ */ jsx("polyline", { points: "15 3 21 3 21 9" }),
    /* @__PURE__ */ jsx("line", { x1: "10", y1: "14", x2: "21", y2: "3" })
  ] });
}
function UploadIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" }),
    /* @__PURE__ */ jsx("polyline", { points: "17 8 12 3 7 8" }),
    /* @__PURE__ */ jsx("line", { x1: "12", y1: "3", x2: "12", y2: "15" })
  ] });
}
function CopyIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("rect", { x: "9", y: "9", width: "13", height: "13", rx: "2" }),
    /* @__PURE__ */ jsx("path", { d: "M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" })
  ] });
}
function DownloadIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" }),
    /* @__PURE__ */ jsx("polyline", { points: "7 10 12 15 17 10" }),
    /* @__PURE__ */ jsx("line", { x1: "12", y1: "15", x2: "12", y2: "3" })
  ] });
}
function SettingsIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("circle", { cx: "12", cy: "12", r: "3" }),
    /* @__PURE__ */ jsx("path", { d: "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" })
  ] });
}
function TrashIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("polyline", { points: "3 6 5 6 21 6" }),
    /* @__PURE__ */ jsx("path", { d: "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" })
  ] });
}
function CheckIcon(props) {
  return /* @__PURE__ */ jsx(SvgIcon, { ...props, children: /* @__PURE__ */ jsx("polyline", { points: "20 6 9 17 4 12" }) });
}
function XIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("line", { x1: "18", y1: "6", x2: "6", y2: "18" }),
    /* @__PURE__ */ jsx("line", { x1: "6", y1: "6", x2: "18", y2: "18" })
  ] });
}
function RefreshIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("path", { d: "M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" }),
    /* @__PURE__ */ jsx("path", { d: "M3 3v5h5" }),
    /* @__PURE__ */ jsx("path", { d: "M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16" }),
    /* @__PURE__ */ jsx("path", { d: "M16 16h5v5" })
  ] });
}
function StudioIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("rect", { x: "3", y: "3", width: "18", height: "18", rx: "3" }),
    /* @__PURE__ */ jsx("path", { d: "M9 3v18" }),
    /* @__PURE__ */ jsx("path", { d: "m14 14 2-2 3 3" }),
    /* @__PURE__ */ jsx("circle", { cx: "14.5", cy: "9.5", r: "1.2" })
  ] });
}
function HistoryIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("circle", { cx: "12", cy: "12", r: "9" }),
    /* @__PURE__ */ jsx("polyline", { points: "12 7 12 12 15.5 14" })
  ] });
}
function GalleryIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("rect", { x: "3", y: "3", width: "18", height: "18", rx: "3" }),
    /* @__PURE__ */ jsx("circle", { cx: "9", cy: "9", r: "1.8" }),
    /* @__PURE__ */ jsx("path", { d: "m21 15-4-4a2 2 0 0 0-2.8 0L6 21" })
  ] });
}
function TemplatesIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("rect", { x: "3", y: "3", width: "18", height: "7", rx: "2" }),
    /* @__PURE__ */ jsx("rect", { x: "3", y: "13", width: "8", height: "8", rx: "2" }),
    /* @__PURE__ */ jsx("rect", { x: "14", y: "13", width: "7", height: "8", rx: "2" })
  ] });
}
function ChevronRightIcon(props) {
  return /* @__PURE__ */ jsx(SvgIcon, { ...props, children: /* @__PURE__ */ jsx("path", { d: "m9 18 6-6-6-6" }) });
}
function ChevronDownIcon(props) {
  return /* @__PURE__ */ jsx(SvgIcon, { ...props, children: /* @__PURE__ */ jsx("path", { d: "m6 9 6 6 6-6" }) });
}
function GripVerticalIcon(props) {
  return /* @__PURE__ */ jsxs(SvgIcon, { ...props, children: [
    /* @__PURE__ */ jsx("circle", { cx: "9", cy: "6", r: "1.2", fill: "currentColor", stroke: "none" }),
    /* @__PURE__ */ jsx("circle", { cx: "15", cy: "6", r: "1.2", fill: "currentColor", stroke: "none" }),
    /* @__PURE__ */ jsx("circle", { cx: "9", cy: "12", r: "1.2", fill: "currentColor", stroke: "none" }),
    /* @__PURE__ */ jsx("circle", { cx: "15", cy: "12", r: "1.2", fill: "currentColor", stroke: "none" }),
    /* @__PURE__ */ jsx("circle", { cx: "9", cy: "18", r: "1.2", fill: "currentColor", stroke: "none" }),
    /* @__PURE__ */ jsx("circle", { cx: "15", cy: "18", r: "1.2", fill: "currentColor", stroke: "none" })
  ] });
}

// plugins/draw/src/components/GalleryView.tsx
import { Fragment, jsx as jsx2, jsxs as jsxs2 } from "react/jsx-runtime";
function getItemSrc(item) {
  const candidate = item;
  return candidate.thumbDataUrl || candidate.dataUrl || candidate.thumbUrl || candidate.imageUrl || candidate.url || null;
}
function GalleryView({
  items,
  initialTab = "outputs",
  onUploadAsset,
  onToggleStar,
  onReferenceAsset,
  onOpenContextMenu,
  onOpenRecordForImage,
  onDeleteItem
}) {
  const [tab, setTab] = useState2(initialTab);
  const [query, setQuery] = useState2("");
  const [starredOnly, setStarredOnly] = useState2(false);
  const [selectedTag, setSelectedTag] = useState2(null);
  const [uploading, setUploading] = useState2(false);
  const fileInputRef = useRef(null);
  const { outputs, assets } = useMemo(() => {
    const out = [];
    const ast = [];
    for (const item of items) {
      if (item.kind === "asset") ast.push(item);
      else out.push(item);
    }
    return { outputs: out, assets: ast };
  }, [items]);
  const assetTags = useMemo(() => {
    const tagCounts = /* @__PURE__ */ new Map();
    for (const asset of assets) {
      for (const tag of asset.tags ?? []) {
        const clean = String(tag).trim();
        if (!clean) continue;
        tagCounts.set(clean, (tagCounts.get(clean) ?? 0) + 1);
      }
    }
    return Array.from(tagCounts.entries()).sort((a, b) => b[1] - a[1]);
  }, [assets]);
  const visibleItems = useMemo(() => {
    const base = tab === "outputs" ? outputs : assets;
    const q = query.trim().toLowerCase();
    return base.filter((item) => {
      if (tab === "outputs" && starredOnly && !item.starred) return false;
      if (tab === "assets" && selectedTag && !(item.tags ?? []).includes(selectedTag)) {
        return false;
      }
      if (!q) return true;
      const inTitle = (item.title || "").toLowerCase().includes(q);
      const inTags = (item.tags ?? []).some((t) => t.toLowerCase().includes(q));
      const inModel = (item.provenance?.modelId || "").toLowerCase().includes(q);
      const inPrompt = (item.provenance?.prompt || "").toLowerCase().includes(q);
      return inTitle || inTags || inModel || inPrompt;
    });
  }, [tab, outputs, assets, query, starredOnly, selectedTag]);
  const handleFileChange = async (e) => {
    const files = e.target.files ? Array.from(e.target.files) : [];
    e.target.value = "";
    if (files.length === 0) return;
    setUploading(true);
    try {
      for (const file of files) {
        await onUploadAsset(file);
      }
      setTab("assets");
    } finally {
      setUploading(false);
    }
  };
  return /* @__PURE__ */ jsxs2("div", { className: "dimo-draw-page-scroll", children: [
    /* @__PURE__ */ jsx2(
      "input",
      {
        ref: fileInputRef,
        type: "file",
        accept: "image/*",
        multiple: true,
        onChange: (e) => void handleFileChange(e),
        style: { display: "none" }
      }
    ),
    /* @__PURE__ */ jsxs2("div", { className: "dimo-draw-page-header", children: [
      /* @__PURE__ */ jsxs2("div", { children: [
        /* @__PURE__ */ jsx2("div", { className: "dimo-draw-page-title", children: "\u56FE\u7247\u5E93" }),
        /* @__PURE__ */ jsx2("div", { className: "dimo-draw-page-sub", children: "\u53F3\u952E\u56FE\u7247\u53EF\u590D\u5236\u3001\u53E6\u5B58\u4E3A\u6216\u6253\u5F00\u6240\u5C5E\u7ED8\u753B\u8BB0\u5F55" })
      ] }),
      /* @__PURE__ */ jsxs2("div", { className: "dimo-draw-toolbar-group", style: { flexWrap: "wrap" }, children: [
        /* @__PURE__ */ jsxs2("div", { className: "dimo-draw-seg-control", role: "tablist", "aria-label": "\u56FE\u7247\u5E93\u5206\u533A", children: [
          /* @__PURE__ */ jsxs2(
            "button",
            {
              type: "button",
              role: "tab",
              "aria-selected": tab === "outputs",
              onClick: () => setTab("outputs"),
              className: `dimo-draw-seg-item dimo-draw-tnum ${tab === "outputs" ? "active" : ""}`,
              children: [
                "\u4EA7\u7269 (",
                outputs.length,
                ")"
              ]
            }
          ),
          /* @__PURE__ */ jsxs2(
            "button",
            {
              type: "button",
              role: "tab",
              "aria-selected": tab === "assets",
              onClick: () => setTab("assets"),
              className: `dimo-draw-seg-item dimo-draw-tnum ${tab === "assets" ? "active" : ""}`,
              children: [
                "\u7D20\u6750 (",
                assets.length,
                ")"
              ]
            }
          )
        ] }),
        /* @__PURE__ */ jsx2(
          "input",
          {
            type: "search",
            value: query,
            onChange: (e) => setQuery(e.target.value),
            placeholder: tab === "outputs" ? "\u641C\u7D22\u4EA7\u7269\u2026" : "\u641C\u7D22\u7D20\u6750\u2026",
            "aria-label": "\u641C\u7D22\u56FE\u7247\u5E93",
            className: "dimo-draw-input",
            style: { width: 176 }
          }
        ),
        tab === "outputs" ? /* @__PURE__ */ jsxs2(
          "button",
          {
            type: "button",
            onClick: () => setStarredOnly((v) => !v),
            className: `dimo-draw-btn dimo-draw-btn-sm ${starredOnly ? "dimo-draw-btn-primary" : "dimo-draw-btn-secondary"}`,
            title: "\u4EC5\u663E\u793A\u5DF2\u6536\u85CF",
            children: [
              /* @__PURE__ */ jsx2(StarIcon, { size: 12, filled: starredOnly }),
              "\u6536\u85CF"
            ]
          }
        ) : null,
        /* @__PURE__ */ jsxs2(
          "button",
          {
            type: "button",
            disabled: uploading,
            onClick: () => fileInputRef.current?.click(),
            className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
            children: [
              /* @__PURE__ */ jsx2(UploadIcon, { size: 12 }),
              uploading ? "\u5BFC\u5165\u4E2D\u2026" : "\u5BFC\u5165\u7D20\u6750"
            ]
          }
        )
      ] })
    ] }),
    tab === "assets" && assetTags.length > 0 ? /* @__PURE__ */ jsxs2("div", { style: { display: "flex", flexWrap: "wrap", gap: 6, marginBottom: 14 }, children: [
      /* @__PURE__ */ jsx2(
        "button",
        {
          type: "button",
          onClick: () => setSelectedTag(null),
          className: `dimo-draw-btn dimo-draw-btn-xs ${selectedTag === null ? "dimo-draw-btn-primary" : "dimo-draw-btn-secondary"}`,
          children: "\u5168\u90E8"
        }
      ),
      assetTags.map(([tag, count]) => {
        const active = selectedTag === tag;
        return /* @__PURE__ */ jsxs2(
          "button",
          {
            type: "button",
            onClick: () => setSelectedTag(active ? null : tag),
            className: `dimo-draw-btn dimo-draw-btn-xs dimo-draw-tnum ${active ? "dimo-draw-btn-primary" : "dimo-draw-btn-secondary"}`,
            children: [
              "#",
              tag,
              " (",
              count,
              ")"
            ]
          },
          tag
        );
      })
    ] }) : null,
    visibleItems.length === 0 ? /* @__PURE__ */ jsxs2("div", { className: "dimo-draw-gallery-empty", children: [
      /* @__PURE__ */ jsx2("div", { children: tab === "outputs" ? "\u6682\u65E0\u751F\u6210\u4EA7\u7269\uFF0C\u56DE\u5230\u753B\u5BA4\u751F\u6210\u56FE\u7247\u6216\u901A\u8FC7 dimo x draw \u521B\u5EFA" : "\u6682\u65E0\u53C2\u8003\u7D20\u6750\uFF0C\u70B9\u51FB\u53F3\u4E0A\u89D2\u300C\u5BFC\u5165\u7D20\u6750\u300D\u6216\u4ECE\u4EA7\u7269\u53F3\u952E\u8F6C\u5B58" }),
      tab === "assets" ? /* @__PURE__ */ jsxs2(
        "button",
        {
          type: "button",
          onClick: () => fileInputRef.current?.click(),
          className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
          style: { marginTop: 12 },
          children: [
            /* @__PURE__ */ jsx2(UploadIcon, { size: 12 }),
            "\u9009\u62E9\u672C\u5730\u56FE\u7247\u5BFC\u5165"
          ]
        }
      ) : null
    ] }) : /* @__PURE__ */ jsx2("div", { className: "dimo-draw-masonry-grid", children: visibleItems.map((item) => {
      const src = getItemSrc(item);
      return /* @__PURE__ */ jsxs2(
        "div",
        {
          className: `dimo-draw-media-tile ${item.starred ? "is-starred" : ""}`,
          onContextMenu: (e) => {
            e.preventDefault();
            onOpenContextMenu(e, item.id);
          },
          onClick: () => {
            if (item.kind === "asset") onReferenceAsset(item);
          },
          onDoubleClick: () => {
            if (item.kind === "output" && onOpenRecordForImage) {
              onOpenRecordForImage(item.id);
            }
          },
          children: [
            src ? /* @__PURE__ */ jsx2("img", { src, alt: "", loading: "lazy", draggable: false }) : /* @__PURE__ */ jsx2("div", { className: "dimo-draw-media-tile-placeholder" }),
            /* @__PURE__ */ jsx2(
              "div",
              {
                className: "dimo-draw-media-tile-icons",
                onClick: (e) => e.stopPropagation(),
                children: item.kind === "output" ? /* @__PURE__ */ jsx2(
                  "button",
                  {
                    type: "button",
                    className: `dimo-draw-media-icon-btn ${item.starred ? "is-pinned" : ""}`,
                    onClick: () => void onToggleStar(item.id),
                    title: item.starred ? "\u53D6\u6D88\u6536\u85CF" : "\u6536\u85CF",
                    "aria-label": item.starred ? "\u53D6\u6D88\u6536\u85CF" : "\u6536\u85CF",
                    children: /* @__PURE__ */ jsx2(StarIcon, { size: 12, filled: item.starred })
                  }
                ) : /* @__PURE__ */ jsxs2(Fragment, { children: [
                  /* @__PURE__ */ jsx2(
                    "button",
                    {
                      type: "button",
                      className: "dimo-draw-media-icon-btn",
                      onClick: () => onReferenceAsset(item),
                      title: "\u5F15\u7528\u5230\u5F53\u524D\u753B\u5BA4",
                      "aria-label": "\u5F15\u7528\u5230\u5F53\u524D\u753B\u5BA4",
                      children: /* @__PURE__ */ jsx2(PlusIcon, { size: 12 })
                    }
                  ),
                  onDeleteItem ? /* @__PURE__ */ jsx2(
                    "button",
                    {
                      type: "button",
                      className: "dimo-draw-media-icon-btn",
                      onClick: () => void onDeleteItem(item.id),
                      title: "\u5220\u9664\u7D20\u6750",
                      "aria-label": "\u5220\u9664\u7D20\u6750",
                      children: /* @__PURE__ */ jsx2(TrashIcon, { size: 12 })
                    }
                  ) : null
                ] })
              }
            )
          ]
        },
        item.id
      );
    }) })
  ] });
}

// plugins/draw/src/components/RecordsView.tsx
import { useMemo as useMemo2, useState as useState3 } from "react";

// plugins/draw/src/data/templateCovers.ts
function toSvgDataUri(svg) {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg.trim())}`;
}
var BUILTIN_TEMPLATE_COVERS = {
  // 1. Product Hero (16:9 -> 640x360)
  "tpl-product-hero": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f2f2f0"/>
          <stop offset="100%" stop-color="#dcdcd8"/>
        </linearGradient>
        <linearGradient id="body" x1="0" y1="0" x2="1" y2="0.4">
          <stop offset="0%" stop-color="#3a3d42"/>
          <stop offset="35%" stop-color="#686d75"/>
          <stop offset="68%" stop-color="#282b30"/>
          <stop offset="100%" stop-color="#191b1f"/>
        </linearGradient>
        <radialGradient id="glow" cx="35%" cy="20%" r="62%">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.85"/>
          <stop offset="100%" stop-color="#ffffff" stop-opacity="0"/>
        </radialGradient>
        <linearGradient id="plinth" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#e9e8e4"/>
          <stop offset="100%" stop-color="#cfcec8"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <rect width="640" height="360" fill="url(#glow)"/>
      <ellipse cx="326" cy="276" rx="166" ry="22" fill="#000" opacity="0.11"/>
      <rect x="116" y="260" width="408" height="100" rx="16" fill="url(#plinth)"/>
      <rect x="226" y="70" width="188" height="196" rx="32" fill="url(#body)"/>
      <rect x="238" y="82" width="164" height="172" rx="24" fill="none" stroke="#ffffff" stroke-opacity="0.16" stroke-width="2"/>
      <circle cx="320" cy="146" r="42" fill="#17191d" stroke="#8a9099" stroke-opacity="0.45" stroke-width="2.5"/>
      <circle cx="320" cy="146" r="22" fill="#2c3037"/>
      <circle cx="310" cy="136" r="6" fill="#ffffff" opacity="0.28"/>
      <rect x="276" y="214" width="88" height="7" rx="3.5" fill="#a8afb8" opacity="0.45"/>
      <circle cx="378" cy="218" r="3.5" fill="#86b300"/>
    </svg>
  `),
  // 2. UI App Icon (1:1 -> 480x480)
  "tpl-ui-icon-pack": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 480">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f7f7f8"/>
          <stop offset="100%" stop-color="#e5e7eb"/>
        </linearGradient>
        <linearGradient id="tile" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#2c2f36"/>
          <stop offset="100%" stop-color="#14161a"/>
        </linearGradient>
        <linearGradient id="prism" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ffffff"/>
          <stop offset="55%" stop-color="#cbd5e1"/>
          <stop offset="100%" stop-color="#64748b"/>
        </linearGradient>
      </defs>
      <rect width="480" height="480" fill="url(#bg)"/>
      <rect x="108" y="108" width="264" height="264" rx="64" fill="#000" opacity="0.12" transform="translate(0,14)"/>
      <rect x="108" y="108" width="264" height="264" rx="64" fill="url(#tile)"/>
      <rect x="114" y="114" width="252" height="252" rx="58" fill="none" stroke="#ffffff" stroke-opacity="0.16" stroke-width="2"/>
      <polygon points="240,160 318,298 162,298" fill="url(#prism)" opacity="0.95"/>
      <polygon points="240,160 318,298 240,264" fill="#94a3b8" opacity="0.55"/>
      <circle cx="240" cy="256" r="24" fill="#3b82f6" opacity="0.82"/>
      <circle cx="233" cy="249" r="7.5" fill="#ffffff" opacity="0.65"/>
    </svg>
  `),
  // 3. Editorial Poster (3:4 -> 480x640)
  "tpl-editorial-poster": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 640">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#1e2229"/>
          <stop offset="100%" stop-color="#111318"/>
        </linearGradient>
        <linearGradient id="beam" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#e2e8f0" stop-opacity="0.9"/>
          <stop offset="100%" stop-color="#64748b" stop-opacity="0.12"/>
        </linearGradient>
      </defs>
      <rect width="480" height="640" fill="url(#bg)"/>
      <rect x="56" y="64" width="152" height="14" rx="7" fill="#e2e8f0" opacity="0.86"/>
      <rect x="56" y="92" width="88" height="7" rx="3.5" fill="#94a3b8" opacity="0.55"/>
      <circle cx="240" cy="340" r="158" fill="none" stroke="#ffffff" stroke-opacity="0.12" stroke-width="1.5"/>
      <circle cx="240" cy="340" r="106" fill="url(#beam)"/>
      <rect x="134" y="234" width="212" height="212" rx="106" fill="none" stroke="#ffffff" stroke-opacity="0.24" stroke-width="1.5"/>
      <rect x="276" y="458" width="148" height="98" rx="16" fill="#d97757" opacity="0.9"/>
      <line x1="56" y1="556" x2="246" y2="556" stroke="#ffffff" stroke-opacity="0.2" stroke-width="1.5"/>
    </svg>
  `),
  // 4. Minimalist Architecture Daylight (4:3 -> 640x480)
  "tpl-architecture-daylight": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 480">
      <defs>
        <linearGradient id="wall" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ede8df"/>
          <stop offset="100%" stop-color="#cfc7ba"/>
        </linearGradient>
        <linearGradient id="sun" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#fffdf8" stop-opacity="0.92"/>
          <stop offset="100%" stop-color="#e8dcc8" stop-opacity="0.25"/>
        </linearGradient>
      </defs>
      <rect width="640" height="480" fill="url(#wall)"/>
      <rect x="0" y="362" width="640" height="118" fill="#bfb6a8"/>
      <path d="M112,362 L112,172 A94,94 0 0,1 300,172 L300,362 Z" fill="#9e9587"/>
      <path d="M144,362 L144,184 A72,72 0 0,1 288,184 L288,362 Z" fill="#e8e2d7"/>
      <polygon points="288,64 552,196 456,418 158,362" fill="url(#sun)"/>
      <rect x="434" y="0" width="206" height="362" fill="#c7bfb1" opacity="0.5"/>
      <polygon points="434,362 640,362 640,480 364,480" fill="#a89f90" opacity="0.55"/>
    </svg>
  `),
  // 5. Wabi-Sabi Botanical Ceramic (3:4 -> 480x640)
  "tpl-botanical-ceramic": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 640">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#f5f1e8"/>
          <stop offset="100%" stop-color="#e3dacb"/>
        </linearGradient>
        <linearGradient id="vase" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0%" stop-color="#d9cfc0"/>
          <stop offset="42%" stop-color="#f2ece2"/>
          <stop offset="100%" stop-color="#b8ac99"/>
        </linearGradient>
      </defs>
      <rect width="480" height="640" fill="url(#bg)"/>
      <rect x="0" y="492" width="480" height="148" fill="#d8cebe"/>
      <ellipse cx="246" cy="516" rx="92" ry="17" fill="#7a6f5e" opacity="0.22"/>
      <path d="M240,316 C236,240 274,186 336,120" fill="none" stroke="#5c6b53" stroke-width="4.5" stroke-linecap="round"/>
      <path d="M240,316 C222,250 188,208 156,174" fill="none" stroke="#6d7c63" stroke-width="3.6" stroke-linecap="round"/>
      <ellipse cx="326" cy="144" rx="22" ry="9.5" transform="rotate(-32 326 144)" fill="#708462"/>
      <ellipse cx="290" cy="192" rx="19" ry="8.5" transform="rotate(18 290 192)" fill="#849876"/>
      <ellipse cx="182" cy="190" rx="19" ry="8.5" transform="rotate(-24 182 190)" fill="#7d906f"/>
      <ellipse cx="212" cy="238" rx="17" ry="7.5" transform="rotate(28 212 238)" fill="#667859"/>
      <path d="M198,308 C198,308 154,378 164,452 C172,498 202,516 240,516 C278,516 308,498 316,452 C326,378 282,308 282,308 Z" fill="url(#vase)"/>
      <ellipse cx="240" cy="308" rx="42" ry="8.5" fill="#c7bba8"/>
    </svg>
  `),
  // 6. Isometric Frosted Glass Modules (16:9 -> 640x360)
  "tpl-isometric-glass": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f8fafc"/>
          <stop offset="100%" stop-color="#e2e8f0"/>
        </linearGradient>
        <linearGradient id="g1" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.92"/>
          <stop offset="100%" stop-color="#cbd5e1" stop-opacity="0.65"/>
        </linearGradient>
        <linearGradient id="g2" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#93c5fd" stop-opacity="0.68"/>
          <stop offset="100%" stop-color="#3b82f6" stop-opacity="0.32"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <polygon points="320,308 486,226 320,144 154,226" fill="#94a3b8" opacity="0.22"/>
      <polygon points="320,280 476,204 320,128 164,204" fill="url(#g1)" stroke="#ffffff" stroke-width="2"/>
      <polygon points="320,224 462,154 320,84 178,154" fill="url(#g2)" stroke="#ffffff" stroke-opacity="0.8" stroke-width="2"/>
      <polygon points="320,168 428,114 320,60 212,114" fill="url(#g1)" stroke="#ffffff" stroke-width="2"/>
      <circle cx="320" cy="114" r="16" fill="#1e293b" opacity="0.85"/>
    </svg>
  `),
  // 7. Minimalist Luxury Packaging (4:3 -> 640x480)
  "tpl-packaging-minimal": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 480">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#eceae5"/>
          <stop offset="100%" stop-color="#d8d4cb"/>
        </linearGradient>
        <linearGradient id="amber" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0%" stop-color="#6b3e1e"/>
          <stop offset="45%" stop-color="#a66432"/>
          <stop offset="100%" stop-color="#472610"/>
        </linearGradient>
      </defs>
      <rect width="640" height="480" fill="url(#bg)"/>
      <rect x="0" y="356" width="640" height="124" fill="#cfcabf"/>
      <ellipse cx="264" cy="374" rx="88" ry="15" fill="#000" opacity="0.12"/>
      <ellipse cx="412" cy="374" rx="66" ry="13" fill="#000" opacity="0.14"/>
      <rect x="180" y="140" width="154" height="230" rx="10" fill="#f7f5f0" stroke="#d5d0c5" stroke-width="1.5"/>
      <rect x="204" y="198" width="106" height="98" rx="4" fill="#ebe7de"/>
      <rect x="364" y="196" width="96" height="174" rx="18" fill="url(#amber)"/>
      <rect x="388" y="150" width="48" height="46" rx="6" fill="#232323"/>
      <rect x="380" y="244" width="64" height="72" rx="4" fill="#f5f2eb" opacity="0.92"/>
    </svg>
  `),
  // 8. Rainy Cyberpunk Neon Reflections (21:9 -> 640x274)
  "tpl-cyber-reflection": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 274">
      <defs>
        <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#0b1120"/>
          <stop offset="60%" stop-color="#17253a"/>
          <stop offset="100%" stop-color="#0a0f1c"/>
        </linearGradient>
        <radialGradient id="cyan" cx="30%" cy="46%" r="36%">
          <stop offset="0%" stop-color="#38bdf8" stop-opacity="0.72"/>
          <stop offset="100%" stop-color="#38bdf8" stop-opacity="0"/>
        </radialGradient>
        <radialGradient id="amber" cx="72%" cy="42%" r="32%">
          <stop offset="0%" stop-color="#fb923c" stop-opacity="0.68"/>
          <stop offset="100%" stop-color="#fb923c" stop-opacity="0"/>
        </radialGradient>
      </defs>
      <rect width="640" height="274" fill="url(#sky)"/>
      <rect width="640" height="274" fill="url(#cyan)"/>
      <rect width="640" height="274" fill="url(#amber)"/>
      <rect x="52" y="24" width="110" height="162" fill="#0f172a"/>
      <rect x="478" y="14" width="124" height="172" fill="#0f172a"/>
      <rect x="178" y="84" width="52" height="8" rx="4" fill="#38bdf8"/>
      <rect x="412" y="76" width="64" height="8" rx="4" fill="#fb923c"/>
      <rect x="0" y="176" width="640" height="98" fill="#090e1a" opacity="0.82"/>
      <ellipse cx="220" cy="218" rx="115" ry="13" fill="#38bdf8" opacity="0.28"/>
      <ellipse cx="442" cy="216" rx="108" ry="12" fill="#fb923c" opacity="0.26"/>
      <rect x="220" y="152" width="200" height="34" rx="17" fill="#1e293b"/>
      <rect x="236" y="167" width="28" height="5" rx="2.5" fill="#e0f2fe"/>
      <rect x="376" y="167" width="28" height="5" rx="2.5" fill="#fb923c"/>
    </svg>
  `),
  // 9. Modern Ink Wash Mountain Landscape (16:9 -> 640x360)
  "tpl-ink-landscape": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="paper" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#f7f5f0"/>
          <stop offset="100%" stop-color="#e8e4da"/>
        </linearGradient>
        <linearGradient id="m1" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#4a5058" stop-opacity="0.42"/>
          <stop offset="100%" stop-color="#f7f5f0" stop-opacity="0"/>
        </linearGradient>
        <linearGradient id="m2" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#1f242b" stop-opacity="0.72"/>
          <stop offset="100%" stop-color="#2b313a" stop-opacity="0.06"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#paper)"/>
      <circle cx="486" cy="92" r="22" fill="#c94a38" opacity="0.86"/>
      <path d="M0,210 Q140,118 290,184 T640,152 L640,360 L0,360 Z" fill="url(#m1)"/>
      <path d="M0,276 Q180,172 356,238 T640,214 L640,360 L0,360 Z" fill="url(#m2)"/>
      <path d="M0,320 Q240,286 450,312 T640,302 L640,360 L0,360 Z" fill="#181b20" opacity="0.82"/>
    </svg>
  `),
  // 10. Editorial Fashion Studio (3:4 -> 480x640)
  "tpl-fashion-studio": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 640">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#efede9"/>
          <stop offset="100%" stop-color="#d7d2ca"/>
        </linearGradient>
        <linearGradient id="coat" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#faf8f5"/>
          <stop offset="100%" stop-color="#c9c2b6"/>
        </linearGradient>
      </defs>
      <rect width="480" height="640" fill="url(#bg)"/>
      <ellipse cx="340" cy="280" rx="170" ry="260" fill="#ffffff" opacity="0.35"/>
      <circle cx="240" cy="176" r="42" fill="#2c2a29"/>
      <path d="M148,248 C148,226 188,216 240,216 C292,216 332,226 332,248 L374,640 L106,640 Z" fill="url(#coat)"/>
      <path d="M240,216 L278,350 L240,326 L202,350 Z" fill="#2c2a29" opacity="0.86"/>
      <line x1="240" y1="326" x2="240" y2="640" stroke="#9e9689" stroke-width="2" opacity="0.5"/>
    </svg>
  `),
  // 11. Overhead Food Editorial (1:1 -> 480x480)
  "tpl-food-overhead": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 480">
      <defs>
        <linearGradient id="table" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f2efe9"/>
          <stop offset="100%" stop-color="#ddd8ce"/>
        </linearGradient>
      </defs>
      <rect width="480" height="480" fill="url(#table)"/>
      <rect x="28" y="28" width="136" height="424" rx="8" fill="#e6e0d4"/>
      <circle cx="238" cy="252" r="132" fill="#000" opacity="0.08" transform="translate(8,10)"/>
      <circle cx="238" cy="252" r="132" fill="#faf9f5" stroke="#d5cfc4" stroke-width="2"/>
      <circle cx="238" cy="252" r="94" fill="#f0ede6"/>
      <circle cx="238" cy="252" r="62" fill="#829b6d"/>
      <circle cx="238" cy="252" r="52" fill="#6b8257"/>
      <ellipse cx="238" cy="244" rx="34" ry="18" fill="#ebe5d5" opacity="0.72"/>
      <circle cx="394" cy="110" r="50" fill="#faf9f5" stroke="#d5cfc4" stroke-width="2"/>
      <circle cx="394" cy="110" r="35" fill="#7c5032"/>
      <ellipse cx="388" cy="104" rx="16" ry="11" fill="#e6d6c3" opacity="0.65"/>
    </svg>
  `),
  // 12. Abstract Silk Fluid Wallpaper (16:9 -> 640x360)
  "tpl-abstract-wave": toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#f8fafc"/>
          <stop offset="100%" stop-color="#dbeafe"/>
        </linearGradient>
        <linearGradient id="w1" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.95"/>
          <stop offset="50%" stop-color="#93c5fd" stop-opacity="0.65"/>
          <stop offset="100%" stop-color="#3b82f6" stop-opacity="0.45"/>
        </linearGradient>
        <linearGradient id="w2" x1="0" y1="1" x2="1" y2="0">
          <stop offset="0%" stop-color="#e2e8f0" stop-opacity="0.9"/>
          <stop offset="100%" stop-color="#60a5fa" stop-opacity="0.35"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <path d="M-20,256 C120,130 280,312 440,174 C530,96 610,132 660,100 L660,380 L-20,380 Z" fill="url(#w1)"/>
      <path d="M-20,304 C150,196 310,336 490,214 C560,164 620,196 660,172 L660,380 L-20,380 Z" fill="url(#w2)"/>
    </svg>
  `)
};
function makeFallbackCover(seedText) {
  let hash = 0;
  for (let i = 0; i < seedText.length; i += 1) {
    hash = hash * 31 + seedText.charCodeAt(i) >>> 0;
  }
  const palettes = [
    ["#f4f4f5", "#d4d4d8", "#3f3f46", "#71717a"],
    ["#f5f3ef", "#ddd6ca", "#57534e", "#a8a29e"],
    ["#f1f5f9", "#cbd5e1", "#334155", "#64748b"],
    ["#f0f5f3", "#cbd9d3", "#365347", "#739485"]
  ];
  const [c1, c2, c3, c4] = palettes[hash % palettes.length];
  const cx = 220 + hash % 200;
  const cy = 120 + (hash >> 4) % 120;
  return toSvgDataUri(`
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stop-color="${c1}"/>
          <stop offset="100%" stop-color="${c2}"/>
        </linearGradient>
      </defs>
      <rect width="640" height="360" fill="url(#bg)"/>
      <circle cx="${cx}" cy="${cy}" r="110" fill="${c3}" opacity="0.22"/>
      <rect x="${640 - cx - 76}" y="${300 - cy}" width="160" height="160" rx="26" fill="${c4}" opacity="0.26"/>
    </svg>
  `);
}
var EMPTY_RECORD_PLACEHOLDER_16_9 = toSvgDataUri(`
  <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
    <defs>
      <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0%" stop-color="#f5f5f4"/>
        <stop offset="100%" stop-color="#e7e5e4"/>
      </linearGradient>
      <pattern id="dots" width="24" height="24" patternUnits="userSpaceOnUse">
        <circle cx="12" cy="12" r="1.1" fill="#a8a29e" opacity="0.45"/>
      </pattern>
    </defs>
    <rect width="640" height="360" fill="url(#bg)"/>
    <rect width="640" height="360" fill="url(#dots)"/>
    <rect x="282" y="138" width="76" height="60" rx="12" fill="none" stroke="#78716c" stroke-width="2.2" opacity="0.5"/>
    <circle cx="305" cy="158" r="5.5" fill="#78716c" opacity="0.5"/>
    <path d="M292,186 L312,168 L325,180 L336,170 L348,186" fill="none" stroke="#78716c" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" opacity="0.5"/>
  </svg>
`);
function resolveTemplateCoverUrl(tpl) {
  if (typeof tpl.previewImageUrl === "string" && tpl.previewImageUrl.trim()) {
    return tpl.previewImageUrl.trim();
  }
  return BUILTIN_TEMPLATE_COVERS[tpl.id] ?? makeFallbackCover(tpl.id || tpl.name || "template");
}

// plugins/draw/src/components/RecordsView.tsx
import { Fragment as Fragment2, jsx as jsx3, jsxs as jsxs3 } from "react/jsx-runtime";
function resolveImageSrc(item) {
  if (!item) return null;
  const candidate = item;
  return candidate.dataUrl || candidate.thumbDataUrl || candidate.imageUrl || candidate.thumbUrl || candidate.url || null;
}
function getRecordPromptCaption(rec) {
  const firstUser = (rec.messages ?? []).find((m) => m.role === "user" && m.text?.trim());
  if (firstUser?.text?.trim()) return firstUser.text.trim();
  return rec.title || "\u672A\u547D\u540D\u753B\u5BA4";
}
function RecordsView({
  records,
  activeRecordId,
  imageMap,
  onOpenRecord,
  onCreateRecord,
  onRenameRecord,
  onDeleteRecord
}) {
  const [originFilter, setOriginFilter] = useState3("all");
  const [query, setQuery] = useState3("");
  const [editingId, setEditingId] = useState3(null);
  const [editingTitle, setEditingTitle] = useState3("");
  const [confirmDeleteId, setConfirmDeleteId] = useState3(null);
  const [pendingActionId, setPendingActionId] = useState3(null);
  const counts = useMemo2(() => {
    let studio = 0;
    let cli = 0;
    for (const rec of records) {
      if (rec.origin === "cli") cli += 1;
      else studio += 1;
    }
    return { all: records.length, studio, cli };
  }, [records]);
  const filteredRecords = useMemo2(() => {
    const q = query.trim().toLowerCase();
    return records.filter((rec) => {
      if (originFilter !== "all" && rec.origin !== originFilter) return false;
      if (!q) return true;
      const titleMatch = (rec.title || "").toLowerCase().includes(q);
      const promptMatch = getRecordPromptCaption(rec).toLowerCase().includes(q);
      const modelMatch = (rec.params?.modelId || "").toLowerCase().includes(q);
      return titleMatch || promptMatch || modelMatch;
    });
  }, [records, originFilter, query]);
  const startRename = (rec, e) => {
    e.stopPropagation();
    setConfirmDeleteId(null);
    setEditingId(rec.id);
    setEditingTitle(rec.title || "");
  };
  const commitRename = async (recordId) => {
    const next = editingTitle.trim();
    setEditingId(null);
    if (!next) return;
    setPendingActionId(recordId);
    try {
      await onRenameRecord(recordId, next);
    } finally {
      setPendingActionId(null);
    }
  };
  const commitDelete = async (recordId, e) => {
    e.stopPropagation();
    setPendingActionId(recordId);
    try {
      await onDeleteRecord(recordId);
    } finally {
      setConfirmDeleteId(null);
      setPendingActionId(null);
    }
  };
  return /* @__PURE__ */ jsxs3("div", { className: "dimo-draw-page-scroll", children: [
    /* @__PURE__ */ jsxs3("div", { className: "dimo-draw-page-header", children: [
      /* @__PURE__ */ jsxs3("div", { children: [
        /* @__PURE__ */ jsx3("div", { className: "dimo-draw-page-title", children: "\u7ED8\u753B\u8BB0\u5F55" }),
        /* @__PURE__ */ jsx3("div", { className: "dimo-draw-page-sub", children: "\u5B8C\u6574\u4FDD\u5B58\u5BF9\u8BDD\u3001\u53C2\u6570\u4E0E\u65E0\u9650\u753B\u5E03\u72B6\u6001\uFF1BCLI \u5B50\u4EE3\u7406\u751F\u56FE\u81EA\u52A8\u5F52\u6863\u4E8E\u6B64" })
      ] }),
      /* @__PURE__ */ jsxs3("div", { className: "dimo-draw-toolbar-group", style: { flexWrap: "wrap" }, children: [
        /* @__PURE__ */ jsx3("div", { className: "dimo-draw-seg-control", role: "tablist", "aria-label": "\u6765\u6E90\u7B5B\u9009", children: [
          ["all", `\u5168\u90E8 (${counts.all})`],
          ["studio", `\u753B\u5BA4 (${counts.studio})`],
          ["cli", `CLI (${counts.cli})`]
        ].map(([key, label]) => {
          const active = originFilter === key;
          return /* @__PURE__ */ jsx3(
            "button",
            {
              type: "button",
              role: "tab",
              "aria-selected": active,
              onClick: () => setOriginFilter(key),
              className: `dimo-draw-seg-item dimo-draw-tnum ${active ? "active" : ""}`,
              children: label
            },
            key
          );
        }) }),
        /* @__PURE__ */ jsx3(
          "input",
          {
            type: "search",
            value: query,
            onChange: (e) => setQuery(e.target.value),
            placeholder: "\u641C\u7D22\u63D0\u793A\u8BCD\u6216\u8BB0\u5F55\u2026",
            "aria-label": "\u641C\u7D22\u7ED8\u753B\u8BB0\u5F55",
            className: "dimo-draw-input",
            style: { width: 184 }
          }
        ),
        /* @__PURE__ */ jsxs3(
          "button",
          {
            type: "button",
            className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
            onClick: onCreateRecord,
            children: [
              /* @__PURE__ */ jsx3(PlusIcon, { size: 12 }),
              "\u65B0\u5EFA\u7ED8\u753B\u8BB0\u5F55"
            ]
          }
        )
      ] })
    ] }),
    filteredRecords.length === 0 ? /* @__PURE__ */ jsxs3("div", { className: "dimo-draw-gallery-empty", children: [
      /* @__PURE__ */ jsx3("div", { children: query.trim() ? "\u6CA1\u6709\u5339\u914D\u7684\u7ED8\u753B\u8BB0\u5F55" : "\u6682\u65E0\u7ED8\u753B\u8BB0\u5F55" }),
      /* @__PURE__ */ jsxs3(
        "button",
        {
          type: "button",
          onClick: onCreateRecord,
          className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
          style: { marginTop: 12 },
          children: [
            /* @__PURE__ */ jsx3(PlusIcon, { size: 12 }),
            "\u521B\u5EFA\u9996\u6761\u753B\u5BA4\u8BB0\u5F55"
          ]
        }
      )
    ] }) : /* @__PURE__ */ jsx3("div", { className: "dimo-draw-masonry-grid cols-3", children: filteredRecords.map((rec) => {
      const isActive = rec.id === activeRecordId;
      const isEditing = editingId === rec.id;
      const isConfirmingDelete = confirmDeleteId === rec.id;
      const isBusy = pendingActionId === rec.id;
      const nodes = Array.isArray(rec.nodes) ? rec.nodes : [];
      let coverSrc = null;
      for (const node of nodes) {
        const resolved = resolveImageSrc(imageMap[node.imageId]);
        if (resolved) {
          coverSrc = resolved;
          break;
        }
      }
      const promptCaption = getRecordPromptCaption(rec);
      return /* @__PURE__ */ jsxs3(
        "div",
        {
          role: "button",
          tabIndex: 0,
          onClick: () => {
            if (!isEditing && !isConfirmingDelete) {
              onOpenRecord(rec.id);
            }
          },
          onKeyDown: (e) => {
            if ((e.key === "Enter" || e.key === " ") && !isEditing && !isConfirmingDelete) {
              e.preventDefault();
              onOpenRecord(rec.id);
            }
          },
          className: `dimo-draw-record-tile ${isActive ? "is-active" : ""}`,
          style: { opacity: isBusy ? 0.65 : 1 },
          children: [
            /* @__PURE__ */ jsx3(
              "img",
              {
                src: coverSrc || EMPTY_RECORD_PLACEHOLDER_16_9,
                alt: rec.title || "\u7ED8\u753B\u8BB0\u5F55",
                loading: "lazy",
                draggable: false,
                className: "dimo-draw-record-img"
              }
            ),
            rec.origin === "cli" || isActive ? /* @__PURE__ */ jsxs3("div", { className: "dimo-draw-record-top-badges", children: [
              isActive ? /* @__PURE__ */ jsx3("span", { className: "dimo-draw-record-pill is-active", children: "\u5F53\u524D" }) : null,
              rec.origin === "cli" ? /* @__PURE__ */ jsx3("span", { className: "dimo-draw-record-pill", children: "CLI" }) : null
            ] }) : null,
            /* @__PURE__ */ jsx3(
              "div",
              {
                className: "dimo-draw-media-tile-icons",
                onClick: (e) => e.stopPropagation(),
                children: isConfirmingDelete ? /* @__PURE__ */ jsxs3(Fragment2, { children: [
                  /* @__PURE__ */ jsx3(
                    "button",
                    {
                      type: "button",
                      className: "dimo-draw-record-confirm-btn is-danger",
                      onClick: (e) => void commitDelete(rec.id, e),
                      children: "\u5220\u9664"
                    }
                  ),
                  /* @__PURE__ */ jsx3(
                    "button",
                    {
                      type: "button",
                      className: "dimo-draw-record-confirm-btn",
                      onClick: (e) => {
                        e.stopPropagation();
                        setConfirmDeleteId(null);
                      },
                      children: "\u53D6\u6D88"
                    }
                  )
                ] }) : /* @__PURE__ */ jsxs3(Fragment2, { children: [
                  /* @__PURE__ */ jsx3(
                    "button",
                    {
                      type: "button",
                      className: "dimo-draw-media-icon-btn",
                      title: "\u91CD\u547D\u540D\u8BB0\u5F55",
                      "aria-label": "\u91CD\u547D\u540D\u8BB0\u5F55",
                      onClick: (e) => startRename(rec, e),
                      children: /* @__PURE__ */ jsx3(AnnotateIcon, { size: 11 })
                    }
                  ),
                  /* @__PURE__ */ jsx3(
                    "button",
                    {
                      type: "button",
                      className: "dimo-draw-media-icon-btn",
                      title: "\u5220\u9664\u8BB0\u5F55",
                      "aria-label": "\u5220\u9664\u8BB0\u5F55",
                      onClick: (e) => {
                        e.stopPropagation();
                        setEditingId(null);
                        setConfirmDeleteId(rec.id);
                      },
                      children: /* @__PURE__ */ jsx3(TrashIcon, { size: 11 })
                    }
                  )
                ] })
              }
            ),
            /* @__PURE__ */ jsx3("div", { className: "dimo-draw-record-gradient", children: isEditing ? /* @__PURE__ */ jsx3(
              "input",
              {
                type: "text",
                value: editingTitle,
                autoFocus: true,
                className: "dimo-draw-record-inline-input",
                onClick: (e) => e.stopPropagation(),
                onChange: (e) => setEditingTitle(e.target.value),
                onBlur: () => void commitRename(rec.id),
                onKeyDown: (e) => {
                  e.stopPropagation();
                  if (e.key === "Enter") void commitRename(rec.id);
                  else if (e.key === "Escape") setEditingId(null);
                }
              }
            ) : /* @__PURE__ */ jsx3("div", { className: "dimo-draw-record-prompt", title: promptCaption, children: promptCaption }) })
          ]
        },
        rec.id
      );
    }) })
  ] });
}

// plugins/draw/src/components/SettingsPage.tsx
import { useCallback, useEffect as useEffect3, useMemo as useMemo3, useState as useState5 } from "react";

// plugins/draw/worker/providers/catalog.mjs
var SUPPORTED_RESOLUTIONS = Object.freeze(["1K", "2K", "4K"]);
var STANDARD_RATIOS = Object.freeze([
  "1:1",
  "16:9",
  "9:16",
  "4:3",
  "3:4",
  "3:2",
  "2:3",
  "21:9"
]);
var WIDE_RATIOS = Object.freeze(["1:1", "16:9", "9:16", "4:3", "3:4", "3:2", "2:3"]);
var CORE_RATIOS = Object.freeze(["1:1", "16:9", "9:16", "4:3", "3:4"]);
var OPENAI_RATIOS = Object.freeze(["1:1", "3:2", "2:3", "16:9", "9:16"]);
function makeCaps({
  textToImage = true,
  imageEdit = false,
  maskInpaint = false,
  upscale = false,
  transparentBg = false,
  vectorSvg = false,
  supportsSeed = false,
  maxReferenceImages = 0,
  maxBatchCount = 1,
  supportedRatios = CORE_RATIOS,
  supportedResolutions = ["1K", "2K"]
} = {}) {
  return Object.freeze({
    textToImage,
    imageEdit,
    maskInpaint,
    upscale,
    transparentBg,
    vectorSvg,
    supportsSeed,
    maxReferenceImages,
    maxBatchCount,
    supportedRatios: Object.freeze([...supportedRatios]),
    supportedResolutions: Object.freeze([...supportedResolutions])
  });
}
function makeModel(id, label, caps, { enabled = true, extraBody } = {}) {
  const model = { id, label, enabled, capabilities: makeCaps(caps) };
  if (extraBody && Object.keys(extraBody).length > 0) {
    model.extraBody = Object.freeze({ ...extraBody });
  }
  return Object.freeze(model);
}
var PROVIDER_PRESETS = Object.freeze([
  Object.freeze({
    protocol: "openai-images",
    name: "OpenAI \u5B98\u65B9",
    description: "GPT Image 2 \u4E0E 1.5 \u5B98\u65B9\u751F\u56FE/\u5C40\u90E8\u7F16\u8F91\u63A5\u53E3\uFF0C\u652F\u6301\u539F\u751F\u900F\u660E\u5E95\u4E0E\u591A\u53C2\u8003\u56FE\u3002",
    baseUrl: "https://api.openai.com/v1",
    authType: "bearer",
    envVars: Object.freeze(["OPENAI_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("gpt-image-2", "GPT Image 2", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        transparentBg: true,
        maxReferenceImages: 8,
        maxBatchCount: 4,
        supportedRatios: OPENAI_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("gpt-image-2-mini", "GPT Image 2 Mini", {
        imageEdit: true,
        maskInpaint: true,
        transparentBg: true,
        maxReferenceImages: 6,
        maxBatchCount: 4,
        supportedRatios: OPENAI_RATIOS
      }),
      makeModel("gpt-image-1.5", "GPT Image 1.5", {
        imageEdit: true,
        maskInpaint: true,
        transparentBg: true,
        maxReferenceImages: 8,
        maxBatchCount: 4,
        supportedRatios: OPENAI_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "google-gemini-image",
    name: "Google Gemini / Imagen",
    description: "Nano Banana 2 / Pro \u591A\u6A21\u6001\u751F\u56FE\u6539\u56FE\u4E0E Imagen 4 \u9AD8\u4FDD\u771F\u6444\u5F71\u751F\u56FE\u3002",
    baseUrl: "https://generativelanguage.googleapis.com/v1beta",
    authType: "api-key-header",
    authHeader: "x-goog-api-key",
    envVars: Object.freeze(["GEMINI_API_KEY", "GOOGLE_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("gemini-3.1-flash-image-preview", "Nano Banana 2 (Gemini 3.1 Flash Image)", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 8,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("gemini-3-pro-image-preview", "Nano Banana Pro (Gemini 3 Pro Image)", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 8,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("imagen-4.0-ultra-generate-001", "Imagen 4 Ultra", {
        supportsSeed: true,
        maxBatchCount: 1,
        supportedRatios: CORE_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("imagen-4.0-generate-001", "Imagen 4", {
        supportsSeed: true,
        maxBatchCount: 4,
        supportedRatios: CORE_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "bfl-flux",
    name: "Black Forest Labs FLUX",
    description: "FLUX.2 Max / Pro \u65D7\u8230\u751F\u56FE\u6539\u56FE\u4E0E FLUX Kontext \u7CBE\u51C6\u7F16\u8F91\u3002",
    baseUrl: "https://api.bfl.ai/v1",
    authType: "api-key-header",
    authHeader: "x-key",
    envVars: Object.freeze(["BFL_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("flux-2-max", "FLUX.2 Max", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 6,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("flux-2-pro", "FLUX.2 Pro", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("flux-kontext-max", "FLUX Kontext Max", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("flux-pro-1.1-ultra", "FLUX 1.1 Pro Ultra", {
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 1,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["2K", "4K"]
      })
    ])
  }),
  Object.freeze({
    protocol: "volcengine-ark",
    name: "\u5B57\u8282\u706B\u5C71\u65B9\u821F / Seedream",
    description: "\u5373\u68A6 Seedream 4.5 / 4.0 \u4E0E SeedEdit\uFF0C\u4E2D\u6587\u5BA1\u7F8E\u4E0E\u9AD8\u901F\u51FA\u56FE\u3002",
    baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
    authType: "bearer",
    envVars: Object.freeze(["ARK_API_KEY", "VOLCENGINE_ARK_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("doubao-seedream-4-5", "Seedream 4.5", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 6,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }, { extraBody: { watermark: false } }),
      makeModel("doubao-seedream-4-0", "Seedream 4.0", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 6,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }, { extraBody: { watermark: false } }),
      makeModel("doubao-seededit-3-0-i2i", "SeedEdit 3.0 I2I", {
        textToImage: false,
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 1,
        supportedRatios: WIDE_RATIOS
      }, { extraBody: { watermark: false } })
    ])
  }),
  Object.freeze({
    protocol: "dashscope-wanx",
    name: "\u963F\u91CC\u767E\u70BC / Qwen-Image & \u4E07\u76F8",
    description: "\u901A\u4E49\u4E07\u76F8 2.6 \u4E0E Qwen-Image Plus\uFF0C\u64C5\u957F\u4E2D\u6587\u6D77\u62A5\u4E0E\u6587\u5B57\u6392\u7248\u3002",
    baseUrl: "https://dashscope.aliyuncs.com/api/v1",
    authType: "bearer",
    envVars: Object.freeze(["DASHSCOPE_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("wan2.6-t2i", "\u4E07\u76F8 Wan 2.6 T2I", {
        upscale: true,
        supportsSeed: true,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("wan2.6-image", "\u4E07\u76F8 Wan 2.6 \u56FE\u50CF\u7F16\u8F91", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        maxBatchCount: 4,
        supportedRatios: WIDE_RATIOS
      }),
      makeModel("qwen-image-plus", "Qwen-Image Plus", {
        imageEdit: true,
        supportsSeed: true,
        maxBatchCount: 4,
        supportedRatios: WIDE_RATIOS
      }),
      makeModel("qwen-image-edit", "Qwen-Image Edit", {
        textToImage: false,
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 3,
        maxBatchCount: 4,
        supportedRatios: WIDE_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "xai-imagine",
    name: "xAI Grok Imagine",
    description: "xAI Grok Imagine \u6700\u65B0\u751F\u56FE\u4E0E\u7F16\u8F91\u63A5\u53E3\uFF0C\u54CD\u5E94\u8FC5\u901F\u3002",
    baseUrl: "https://api.x.ai/v1",
    authType: "bearer",
    envVars: Object.freeze(["XAI_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("grok-imagine-image-pro", "Grok Imagine Pro", {
        imageEdit: true,
        upscale: true,
        maxReferenceImages: 4,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("grok-imagine-image", "Grok Imagine Image", {
        imageEdit: true,
        maxReferenceImages: 2,
        maxBatchCount: 4,
        supportedRatios: WIDE_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "ideogram",
    name: "Ideogram",
    description: "\u4E13\u4E1A\u5E73\u9762\u8BBE\u8BA1\u3001Logo \u4E0E\u6587\u5B57\u6392\u7248\u6E32\u67D3\uFF0C\u652F\u6301\u98CE\u683C\u53C2\u8003\u56FE\u4E0E Mask Edit\u3002",
    baseUrl: "https://api.ideogram.net/v1/ideogram-v3",
    authType: "api-key-header",
    authHeader: "Api-Key",
    envVars: Object.freeze(["IDEOGRAM_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("V_3", "Ideogram v3", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 3,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("V_3_QUALITY", "Ideogram v3 Quality", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 3,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("V_3_TURBO", "Ideogram v3 Turbo", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 3,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "recraft",
    name: "Recraft",
    description: "Recraft v4 / v3 \u54C1\u724C\u8BBE\u8BA1\u98CE\u683C\u4E0E\u539F\u751F\u77E2\u91CF SVG \u8F93\u51FA\uFF0C\u9002\u5408\u56FE\u6807\u4E0E UI \u7D20\u6750\u3002",
    baseUrl: "https://external.api.recraft.ai/v1",
    authType: "bearer",
    envVars: Object.freeze(["RECRAFT_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("recraftv4", "Recraft v4", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        maxReferenceImages: 2,
        maxBatchCount: 2,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("recraftv3", "Recraft v3", {
        imageEdit: true,
        maskInpaint: true,
        maxReferenceImages: 1,
        maxBatchCount: 2,
        supportedRatios: WIDE_RATIOS
      }),
      makeModel("recraftv3_svg", "Recraft v3 SVG (\u77E2\u91CF)", {
        transparentBg: true,
        vectorSvg: true,
        maxBatchCount: 2,
        supportedRatios: WIDE_RATIOS,
        supportedResolutions: ["1K"]
      })
    ])
  }),
  Object.freeze({
    protocol: "stability-v2",
    name: "Stability AI v2",
    description: "SD 3.5 \u4E0E Stable Image Ultra/Core\uFF0C\u81EA\u5E26\u5C40\u90E8\u91CD\u7ED8\u4E0E\u9AD8\u6E05\u653E\u5927\u7AEF\u70B9\u3002",
    baseUrl: "https://api.stability.ai/v2beta/stable-image",
    authType: "bearer",
    envVars: Object.freeze(["STABILITY_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("sd3.5-large", "Stable Diffusion 3.5 Large", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 1,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("sd3.5-large-turbo", "Stable Diffusion 3.5 Large Turbo", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 1,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("stable-image-ultra", "Stable Image Ultra", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 1,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("stable-image-core", "Stable Image Core", {
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        supportedRatios: STANDARD_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "fal-ai",
    name: "fal.ai \u805A\u5408\u961F\u5217",
    description: "\u4E00\u7AD9\u5F0F\u5F02\u6B65\u961F\u5217\u8C03\u7528 FLUX.2 Pro\u3001Ideogram v3\u3001Seedream 4.5 \u4E0E Recraft v4\u3002",
    baseUrl: "https://queue.fal.run",
    authType: "api-key-header",
    authHeader: "Authorization",
    authPrefix: "Key ",
    envVars: Object.freeze(["FAL_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("fal-ai/flux-2-pro", "FLUX.2 Pro (fal)", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("fal-ai/flux-pro/kontext/max", "FLUX Kontext Max (fal)", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("fal-ai/bytedance/seedream/v4/text-to-image", "Seedream 4.0 (fal)", {
        supportsSeed: true,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("fal-ai/ideogram/v3", "Ideogram v3 (fal)", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 3,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "replicate",
    name: "Replicate",
    description: "Prediction API\uFF0C\u8986\u76D6 FLUX.2\u3001Imagen 4 \u4E0E\u793E\u533A\u5F00\u6E90\u751F\u56FE/LoRA \u6A21\u578B\u3002",
    baseUrl: "https://api.replicate.com/v1",
    authType: "bearer",
    envVars: Object.freeze(["REPLICATE_API_TOKEN"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("black-forest-labs/flux-2-pro", "FLUX.2 Pro (Replicate)", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("google/imagen-4-ultra", "Imagen 4 Ultra (Replicate)", {
        supportsSeed: true,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("black-forest-labs/flux-kontext-pro", "FLUX Kontext Pro (Replicate)", {
        imageEdit: true,
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 2,
        supportedRatios: STANDARD_RATIOS
      }),
      makeModel("ideogram-ai/ideogram-v3-turbo", "Ideogram v3 Turbo (Replicate)", {
        maskInpaint: true,
        supportsSeed: true,
        maxReferenceImages: 2,
        supportedRatios: STANDARD_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "openrouter-image",
    name: "OpenRouter \u591A\u6A21\u6001\u751F\u56FE",
    description: '\u901A\u8FC7 Chat Completions modalities:["image","text"] \u7EDF\u4E00\u8DEF\u7531\u591A\u6A21\u6001\u7ED8\u56FE\u6A21\u578B\u3002',
    baseUrl: "https://openrouter.ai/api/v1",
    authType: "bearer",
    envVars: Object.freeze(["OPENROUTER_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("google/gemini-3-pro-image-preview", "Nano Banana Pro (OpenRouter)", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        maxReferenceImages: 8,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("openai/gpt-image-2", "GPT Image 2 (OpenRouter)", {
        imageEdit: true,
        maskInpaint: true,
        transparentBg: true,
        maxReferenceImages: 8,
        supportedRatios: OPENAI_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("black-forest-labs/flux-2-pro", "FLUX.2 Pro (OpenRouter)", {
        imageEdit: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        supportedRatios: STANDARD_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "comfyui-local",
    name: "\u672C\u5730 ComfyUI",
    description: "\u8FDE\u63A5\u672C\u673A ComfyUI API\uFF08\u9ED8\u8BA4 127.0.0.1:8188\uFF09\uFF0C\u652F\u6301\u5185\u7F6E\u6216\u81EA\u5B9A\u4E49 Workflow JSON\u3002",
    baseUrl: "http://127.0.0.1:8188",
    authType: "none",
    envVars: Object.freeze([]),
    isLocal: true,
    models: Object.freeze([
      makeModel("flux2-dev.safetensors", "FLUX.2 Dev (ComfyUI)", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 2,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("qwen-image.safetensors", "Qwen-Image (ComfyUI)", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 2,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "sd-webui-local",
    name: "\u672C\u5730 SD WebUI / Forge",
    description: "\u8FDE\u63A5\u672C\u673A Automatic1111 / Forge API\uFF08\u9ED8\u8BA4 127.0.0.1:7860\uFF09\uFF0C\u652F\u6301 txt2img \u4E0E img2img/inpaint\u3002",
    baseUrl: "http://127.0.0.1:7860",
    authType: "none",
    envVars: Object.freeze([]),
    isLocal: true,
    models: Object.freeze([
      makeModel("default-checkpoint", "\u5F53\u524D\u52A0\u8F7D Checkpoint", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 1,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS
      })
    ])
  }),
  Object.freeze({
    protocol: "openai-compatible",
    name: "\u81EA\u5B9A\u4E49 OpenAI \u517C\u5BB9\u7F51\u5173",
    description: "\u4EFB\u610F OneAPI / NewAPI / LiteLLM / \u7845\u57FA\u6D41\u52A8 / \u81EA\u5EFA\u4E2D\u8F6C\u670D\u52A1\uFF0C\u9884\u7F6E\u5F53\u524D\u4E3B\u6D41\u65D7\u8230\u751F\u56FE\u6A21\u578B\u3002",
    baseUrl: "https://api.openai.com/v1",
    authType: "bearer",
    envVars: Object.freeze(["OPENAI_API_KEY", "DIMO_DRAW_API_KEY"]),
    isLocal: false,
    models: Object.freeze([
      makeModel("gpt-image-2", "GPT Image 2", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        transparentBg: true,
        maxReferenceImages: 8,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("gpt-image-2.6", "GPT Image 2.6", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        transparentBg: true,
        maxReferenceImages: 8,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("gemini-3-pro-image-preview", "Nano Banana Pro", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 8,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("flux-2-pro", "FLUX.2 Pro", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 4,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      }),
      makeModel("doubao-seedream-4-5", "Seedream 4.5", {
        imageEdit: true,
        maskInpaint: true,
        upscale: true,
        supportsSeed: true,
        maxReferenceImages: 6,
        maxBatchCount: 4,
        supportedRatios: STANDARD_RATIOS,
        supportedResolutions: ["1K", "2K", "4K"]
      })
    ])
  })
]);
var PRESET_BY_PROTOCOL = new Map(PROVIDER_PRESETS.map((preset) => [preset.protocol, preset]));
function getPresetByProtocol(protocol) {
  if (typeof protocol !== "string") return null;
  return PRESET_BY_PROTOCOL.get(protocol) ?? null;
}
function cloneModel(model) {
  const caps = model.capabilities ?? {};
  const cloned = {
    id: model.id,
    label: model.label,
    enabled: model.enabled !== false,
    capabilities: {
      textToImage: Boolean(caps.textToImage),
      imageEdit: Boolean(caps.imageEdit),
      maskInpaint: Boolean(caps.maskInpaint),
      upscale: Boolean(caps.upscale),
      transparentBg: Boolean(caps.transparentBg),
      vectorSvg: Boolean(caps.vectorSvg),
      supportsSeed: Boolean(caps.supportsSeed),
      maxReferenceImages: Number.isFinite(caps.maxReferenceImages) ? caps.maxReferenceImages : 0,
      maxBatchCount: Number.isFinite(caps.maxBatchCount) ? caps.maxBatchCount : 1,
      supportedRatios: Array.isArray(caps.supportedRatios) ? [...caps.supportedRatios] : ["1:1"],
      supportedResolutions: Array.isArray(caps.supportedResolutions) ? [...caps.supportedResolutions] : ["1K"]
    }
  };
  if (model.extraBody && typeof model.extraBody === "object") {
    cloned.extraBody = { ...model.extraBody };
  }
  return cloned;
}
function createProfileFromPreset(protocol, overrides = {}) {
  const preset = getPresetByProtocol(protocol);
  if (!preset) {
    throw new Error(`Unknown image provider protocol: "${String(protocol)}"`);
  }
  const id = typeof overrides.id === "string" && overrides.id.trim() ? overrides.id.trim() : `${preset.protocol}-default`;
  const secretRef = typeof overrides.secretRef === "string" ? overrides.secretRef : preset.isLocal ? "" : `provider:${id}:apiKey`;
  const profile = {
    id,
    name: typeof overrides.name === "string" && overrides.name.trim() ? overrides.name.trim() : preset.name,
    protocol: preset.protocol,
    enabled: overrides.enabled !== void 0 ? Boolean(overrides.enabled) : true,
    baseUrl: typeof overrides.baseUrl === "string" && overrides.baseUrl.trim() ? overrides.baseUrl.trim().replace(/\/+$/, "") : preset.baseUrl,
    secretRef,
    authType: overrides.authType ?? preset.authType,
    models: Array.isArray(overrides.models) ? overrides.models.map(cloneModel) : preset.models.map(cloneModel)
  };
  if (overrides.extraHeaders && typeof overrides.extraHeaders === "object") {
    profile.extraHeaders = { ...overrides.extraHeaders };
  }
  if (overrides.timeoutSec !== void 0) profile.timeoutSec = overrides.timeoutSec;
  if (overrides.maxConcurrency !== void 0) profile.maxConcurrency = overrides.maxConcurrency;
  if (overrides.comfyWorkflowTemplate !== void 0) {
    profile.comfyWorkflowTemplate = overrides.comfyWorkflowTemplate;
  }
  return profile;
}
function isValidHttpUrl(value) {
  if (typeof value !== "string" || !value.trim()) return false;
  try {
    const parsed = new URL(value.trim());
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}
var VALID_AUTH_TYPES = /* @__PURE__ */ new Set(["bearer", "api-key-header", "query", "none"]);
function validateProviderProfiles(profiles) {
  const issues = [];
  const addIssue = (profileIndex, profileId, field, code, message, severity = "error") => {
    issues.push({ profileIndex, profileId, field, severity, code, message });
  };
  if (!Array.isArray(profiles)) {
    addIssue(-1, "", "providerProfiles", "INVALID_PROFILES_LIST", "providerProfiles must be an array.");
    return { valid: false, issues };
  }
  const seenProfileIds = /* @__PURE__ */ new Map();
  profiles.forEach((profile, idx) => {
    const pid = typeof profile?.id === "string" ? profile.id.trim() : "";
    if (!profile || typeof profile !== "object" || Array.isArray(profile)) {
      addIssue(idx, "", `providerProfiles[${idx}]`, "INVALID_PROFILE_OBJECT", `Profile at index ${idx} must be an object.`);
      return;
    }
    if (!pid) {
      addIssue(idx, "", "id", "MISSING_PROFILE_ID", `Profile at index ${idx} is missing a non-empty id.`);
    } else if (seenProfileIds.has(pid)) {
      addIssue(idx, pid, "id", "DUPLICATE_PROFILE_ID", `Duplicate profile id "${pid}" (first seen at index ${seenProfileIds.get(pid)}).`);
    } else {
      seenProfileIds.set(pid, idx);
    }
    if (typeof profile.name !== "string" || !profile.name.trim()) {
      addIssue(idx, pid, "name", "MISSING_PROFILE_NAME", `Profile "${pid || idx}" is missing a display name.`);
    }
    const isMock = profile.protocol === "mock-demo";
    const preset = getPresetByProtocol(profile.protocol);
    if (!preset && !isMock) {
      addIssue(idx, pid, "protocol", "UNKNOWN_PROTOCOL", `Unsupported protocol "${String(profile.protocol)}".`);
    }
    if (!isMock && !isValidHttpUrl(profile.baseUrl)) {
      addIssue(idx, pid, "baseUrl", "INVALID_BASE_URL", `Profile "${pid || idx}" has invalid baseUrl "${String(profile.baseUrl ?? "")}". Expected http(s) URL.`);
    }
    if (profile.authType !== void 0 && !VALID_AUTH_TYPES.has(profile.authType)) {
      addIssue(idx, pid, "authType", "INVALID_AUTH_TYPE", `Invalid authType "${String(profile.authType)}".`);
    }
    const requiresSecret = !isMock && !preset?.isLocal && profile.authType !== "none";
    if (requiresSecret && (typeof profile.secretRef !== "string" || !profile.secretRef.trim())) {
      addIssue(idx, pid, "secretRef", "MISSING_SECRET_REF", `Profile "${pid || idx}" has no secretRef configured (will rely on environment variable fallback if set).`, "warning");
    }
    if (profile.timeoutSec !== void 0 && (typeof profile.timeoutSec !== "number" || !Number.isFinite(profile.timeoutSec) || profile.timeoutSec < 5 || profile.timeoutSec > 600)) {
      addIssue(idx, pid, "timeoutSec", "INVALID_TIMEOUT", `timeoutSec must be a number between 5 and 600 (got ${String(profile.timeoutSec)}).`);
    }
    if (profile.maxConcurrency !== void 0 && (!Number.isInteger(profile.maxConcurrency) || profile.maxConcurrency < 1 || profile.maxConcurrency > 16)) {
      addIssue(idx, pid, "maxConcurrency", "INVALID_CONCURRENCY", `maxConcurrency must be an integer between 1 and 16 (got ${String(profile.maxConcurrency)}).`);
    }
    if (profile.extraHeaders !== void 0) {
      if (!profile.extraHeaders || typeof profile.extraHeaders !== "object" || Array.isArray(profile.extraHeaders)) {
        addIssue(idx, pid, "extraHeaders", "INVALID_EXTRA_HEADERS", "extraHeaders must be a plain key-value object of strings.");
      } else {
        for (const [k, v] of Object.entries(profile.extraHeaders)) {
          if (typeof v !== "string") {
            addIssue(idx, pid, `extraHeaders.${k}`, "INVALID_HEADER_VALUE", `Header "${k}" value must be a string.`);
          }
        }
      }
    }
    if (typeof profile.comfyWorkflowTemplate === "string" && profile.comfyWorkflowTemplate.trim()) {
      try {
        const parsed = JSON.parse(profile.comfyWorkflowTemplate);
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          addIssue(idx, pid, "comfyWorkflowTemplate", "INVALID_COMFY_WORKFLOW", "comfyWorkflowTemplate must be a JSON object.");
        }
      } catch (err) {
        addIssue(idx, pid, "comfyWorkflowTemplate", "INVALID_COMFY_WORKFLOW_JSON", `comfyWorkflowTemplate is not valid JSON: ${err.message}`);
      }
    }
    if (!Array.isArray(profile.models)) {
      addIssue(idx, pid, "models", "INVALID_MODELS_LIST", `Profile "${pid || idx}" models must be an array.`);
      return;
    }
    if (profile.models.length === 0) {
      addIssue(idx, pid, "models", "EMPTY_MODELS_LIST", `Profile "${pid || idx}" must configure at least one model.`);
      return;
    }
    const seenModelIds = /* @__PURE__ */ new Set();
    profile.models.forEach((model, mIdx) => {
      const mField = `models[${mIdx}]`;
      if (!model || typeof model !== "object" || Array.isArray(model)) {
        addIssue(idx, pid, mField, "INVALID_MODEL_OBJECT", `Model at index ${mIdx} must be an object.`);
        return;
      }
      const mid = typeof model.id === "string" ? model.id.trim() : "";
      if (!mid) {
        addIssue(idx, pid, `${mField}.id`, "MISSING_MODEL_ID", `Model at index ${mIdx} is missing a non-empty id.`);
      } else if (seenModelIds.has(mid)) {
        addIssue(idx, pid, `${mField}.id`, "DUPLICATE_MODEL_ID", `Duplicate model id "${mid}" in profile "${pid || idx}".`);
      } else {
        seenModelIds.add(mid);
      }
      if (typeof model.label !== "string" || !model.label.trim()) {
        addIssue(idx, pid, `${mField}.label`, "MISSING_MODEL_LABEL", `Model "${mid || mIdx}" is missing a display label.`);
      }
      const caps = model.capabilities;
      if (!caps || typeof caps !== "object" || Array.isArray(caps)) {
        addIssue(idx, pid, `${mField}.capabilities`, "MISSING_MODEL_CAPABILITIES", `Model "${mid || mIdx}" is missing a capabilities object.`);
        return;
      }
      if (!Array.isArray(caps.supportedRatios) || caps.supportedRatios.length === 0) {
        addIssue(idx, pid, `${mField}.capabilities.supportedRatios`, "INVALID_SUPPORTED_RATIOS", `Model "${mid || mIdx}" must declare at least one supported ratio.`);
      }
      if (!Array.isArray(caps.supportedResolutions) || caps.supportedResolutions.length === 0 || caps.supportedResolutions.some((r) => !SUPPORTED_RESOLUTIONS.includes(r))) {
        addIssue(idx, pid, `${mField}.capabilities.supportedResolutions`, "INVALID_SUPPORTED_RESOLUTIONS", `Model "${mid || mIdx}" supportedResolutions must be a non-empty subset of ['1K', '2K', '4K'].`);
      }
      if (!Number.isInteger(caps.maxBatchCount) || caps.maxBatchCount < 1) {
        addIssue(idx, pid, `${mField}.capabilities.maxBatchCount`, "INVALID_MAX_BATCH_COUNT", `Model "${mid || mIdx}" maxBatchCount must be an integer >= 1.`);
      }
      if (!Number.isInteger(caps.maxReferenceImages) || caps.maxReferenceImages < 0) {
        addIssue(idx, pid, `${mField}.capabilities.maxReferenceImages`, "INVALID_MAX_REFERENCE_IMAGES", `Model "${mid || mIdx}" maxReferenceImages must be an integer >= 0.`);
      }
    });
  });
  return {
    valid: issues.every((issue) => issue.severity !== "error"),
    issues
  };
}

// plugins/draw/src/components/TahoeControls.tsx
import { useEffect as useEffect2, useRef as useRef2, useState as useState4 } from "react";
import { jsx as jsx4, jsxs as jsxs4 } from "react/jsx-runtime";
function TahoeSelect({
  value,
  options,
  placeholder = "\u8BF7\u9009\u62E9",
  ariaLabel,
  disabled = false,
  size = "md",
  align = "left",
  className = "",
  onChange
}) {
  const [open, setOpen] = useState4(false);
  const wrapRef = useRef2(null);
  useEffect2(() => {
    if (!open) return;
    const onPointerDown = (e) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);
  const current = options.find((opt) => opt.value === value) ?? null;
  return /* @__PURE__ */ jsxs4(
    "div",
    {
      ref: wrapRef,
      className: `dimo-draw-tahoe-select ${size === "sm" ? "is-sm" : ""} ${className}`.trim(),
      children: [
        /* @__PURE__ */ jsxs4(
          "button",
          {
            type: "button",
            role: "combobox",
            "aria-expanded": open,
            "aria-haspopup": "listbox",
            "aria-label": ariaLabel,
            disabled,
            className: `dimo-draw-tahoe-select-trigger ${open ? "open" : ""}`,
            onClick: () => setOpen((v) => !v),
            children: [
              /* @__PURE__ */ jsx4("span", { className: "dimo-draw-tahoe-select-label", children: current ? current.label : placeholder }),
              current?.badge ? /* @__PURE__ */ jsx4("span", { className: "dimo-draw-badge", style: { flexShrink: 0 }, children: current.badge }) : null,
              /* @__PURE__ */ jsx4(ChevronDownIcon, { size: 13, className: "dimo-draw-tahoe-select-caret" })
            ]
          }
        ),
        open ? /* @__PURE__ */ jsx4(
          "div",
          {
            role: "listbox",
            className: `dimo-draw-tahoe-select-menu ${align === "right" ? "align-right" : ""}`,
            children: options.length > 0 ? options.map((opt) => {
              const selected = opt.value === value;
              return /* @__PURE__ */ jsxs4(
                "button",
                {
                  type: "button",
                  role: "option",
                  "aria-selected": selected,
                  disabled: opt.disabled,
                  className: `dimo-draw-tahoe-select-item ${selected ? "active" : ""}`,
                  onClick: () => {
                    setOpen(false);
                    if (opt.value !== value) onChange(opt.value);
                  },
                  children: [
                    /* @__PURE__ */ jsxs4("span", { className: "dimo-draw-tahoe-select-item-main", children: [
                      /* @__PURE__ */ jsx4("span", { className: "dimo-draw-tahoe-select-item-text", children: opt.label }),
                      opt.badge ? /* @__PURE__ */ jsx4("span", { className: "dimo-draw-badge", children: opt.badge }) : null
                    ] }),
                    selected ? /* @__PURE__ */ jsx4(CheckIcon, { size: 12 }) : null
                  ]
                },
                opt.value
              );
            }) : /* @__PURE__ */ jsx4("div", { className: "dimo-draw-tahoe-select-empty", children: placeholder })
          }
        ) : null
      ]
    }
  );
}
function TahoeCheckbox({ checked, label, disabled = false, onChange }) {
  return /* @__PURE__ */ jsxs4(
    "button",
    {
      type: "button",
      role: "checkbox",
      "aria-checked": checked,
      disabled,
      className: `dimo-draw-tahoe-check ${checked ? "checked" : ""}`,
      onClick: () => onChange(!checked),
      children: [
        /* @__PURE__ */ jsx4("span", { className: "dimo-draw-tahoe-check-box", "aria-hidden": "true", children: checked ? /* @__PURE__ */ jsx4(CheckIcon, { size: 11, strokeWidth: 2.4 }) : null }),
        /* @__PURE__ */ jsx4("span", { className: "dimo-draw-tahoe-check-label", children: label })
      ]
    }
  );
}
function TahoeSlider({
  value,
  min,
  max,
  step = 1,
  disabled = false,
  ariaLabel,
  onChange
}) {
  const clamped = Math.min(max, Math.max(min, value));
  const pct = max > min ? (clamped - min) / (max - min) * 100 : 0;
  return /* @__PURE__ */ jsxs4(
    "div",
    {
      className: `dimo-draw-slider-wrap ${disabled ? "disabled" : ""}`,
      style: { "--draw-slider-pct": `${pct}%` },
      children: [
        /* @__PURE__ */ jsx4("div", { className: "dimo-draw-slider-track", "aria-hidden": "true", children: /* @__PURE__ */ jsx4("div", { className: "dimo-draw-slider-fill", style: { width: `${pct}%` } }) }),
        /* @__PURE__ */ jsx4(
          "div",
          {
            className: "dimo-draw-slider-thumb",
            "aria-hidden": "true",
            style: { left: `${pct}%` }
          }
        ),
        /* @__PURE__ */ jsx4(
          "input",
          {
            type: "range",
            min,
            max,
            step,
            disabled,
            "aria-label": ariaLabel,
            value: clamped,
            className: "dimo-draw-slider-native",
            onChange: (e) => onChange(Number(e.target.value))
          }
        )
      ]
    }
  );
}

// plugins/draw/src/components/SettingsPage.tsx
import { Fragment as Fragment3, jsx as jsx5, jsxs as jsxs5 } from "react/jsx-runtime";
var EMPTY_CUSTOM_MODEL = {
  id: "",
  label: "",
  textToImage: true,
  imageEdit: false,
  maskInpaint: false,
  upscale: false,
  transparentBg: false,
  vectorSvg: false
};
var CAP_LABELS = [
  ["textToImage", "\u6587\u751F\u56FE", "Text-to-Image"],
  ["imageEdit", "\u6307\u4EE4\u6539\u56FE", "Image Edit"],
  ["maskInpaint", "\u8499\u7248\u91CD\u7ED8", "Inpaint"],
  ["upscale", "4K \u653E\u5927", "4K Upscale"],
  ["transparentBg", "\u900F\u660E\u5E95", "Alpha PNG"],
  ["vectorSvg", "\u77E2\u91CF SVG", "SVG"]
];
var isLocalProtocol = (protocol) => Boolean(getPresetByProtocol(protocol)?.isLocal);
function normalizeSecretStatus(raw) {
  if (!raw || typeof raw !== "object") return {};
  const out = {};
  for (const [k, v] of Object.entries(raw)) {
    if (typeof v === "boolean") out[k] = { configured: v, source: v ? "secret" : "none" };
    else if (v && typeof v === "object") {
      const obj = v;
      out[k] = { configured: Boolean(obj.configured), source: obj.source, secretRef: obj.secretRef };
    }
  }
  return out;
}
function collectAllConfigIssues(config, extra = []) {
  const issues = [...extra];
  if (!Number.isInteger(config.maxConcurrency) || config.maxConcurrency < 1 || config.maxConcurrency > 8) {
    issues.push({
      field: "maxConcurrency",
      severity: "error",
      message: `\u5168\u5C40\u6700\u5927\u5E76\u53D1\u6570\u5FC5\u987B\u5728 1..8 \u4E4B\u95F4\uFF08\u5F53\u524D\uFF1A${String(config.maxConcurrency)}\uFF09\u3002`
    });
  }
  if (!Number.isFinite(config.requestTimeoutSec) || config.requestTimeoutSec < 15 || config.requestTimeoutSec > 600) {
    issues.push({
      field: "requestTimeoutSec",
      severity: "error",
      message: `\u8BF7\u6C42\u8D85\u65F6\u65F6\u95F4\u5FC5\u987B\u5728 15..600 \u79D2\u4E4B\u95F4\uFF08\u5F53\u524D\uFF1A${String(config.requestTimeoutSec)}\uFF09\u3002`
    });
  }
  if (!config.defaultExportDir.trim()) {
    issues.push({
      field: "defaultExportDir",
      severity: "warning",
      message: "\u672A\u8BBE\u7F6E\u9ED8\u8BA4\u5DE5\u4F5C\u533A\u5BFC\u51FA\u76EE\u5F55\uFF0C\u5C06\u56DE\u9000\u5230 assets/images\u3002"
    });
  }
  const check = validateProviderProfiles(config.providerProfiles);
  for (const issue of check.issues) {
    issues.push({
      field: issue.profileId ? `${issue.profileId}.${issue.field}` : issue.field,
      severity: issue.severity === "warning" ? "warning" : "error",
      message: issue.message
    });
  }
  return issues;
}
function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}
function syncDefaultsFromPriority(config) {
  const enabled = config.providerProfiles.filter((p) => p.enabled !== false);
  const first = enabled[0];
  const firstModel = first?.models.find((m) => m.enabled !== false) ?? first?.models[0];
  return {
    ...config,
    defaultGenerateProfileId: first?.id ?? "",
    defaultGenerateModelId: firstModel?.id ?? ""
  };
}
function SettingsPage({ invoke, embedded = false, onSaved }) {
  const { locale, t } = useDrawI18n();
  const [config, setConfig] = useState5(
    () => normalizeDrawConfig(DEFAULT_DRAW_CONFIG)
  );
  const [secretStatus, setSecretStatus] = useState5({});
  const [storageStat, setStorageStat] = useState5(null);
  const [loading, setLoading] = useState5(true);
  const [saving, setSaving] = useState5(false);
  const [notice, setNotice] = useState5(null);
  const [presetPickerOpen, setPresetPickerOpen] = useState5(false);
  const [editingProfileId, setEditingProfileId] = useState5(null);
  const [draftProfile, setDraftProfile] = useState5(null);
  const [draftApiKey, setDraftApiKey] = useState5("");
  const [draftHeadersText, setDraftHeadersText] = useState5("");
  const [draftComfyText, setDraftComfyText] = useState5("");
  const [draftJsonIssues, setDraftJsonIssues] = useState5([]);
  const [customModel, setCustomModel] = useState5(EMPTY_CUSTOM_MODEL);
  const [connectivity, setConnectivity] = useState5({});
  const [confirmDeleteId, setConfirmDeleteId] = useState5(null);
  const [draggingProfileId, setDraggingProfileId] = useState5(null);
  const [dragOverProfileId, setDragOverProfileId] = useState5(null);
  const loadSettings = useCallback(async () => {
    setLoading(true);
    try {
      const [cfgRes, bootRes] = await Promise.all([
        invoke("draw.config.get", {}),
        invoke("draw.bootstrap", {}).catch(() => null)
      ]);
      const rawCfg = cfgRes?.config ?? cfgRes;
      setConfig(normalizeDrawConfig(rawCfg));
      setSecretStatus(normalizeSecretStatus(cfgRes?.secretStatus));
      if (bootRes?.storageStat && typeof bootRes.storageStat === "object") {
        const st = bootRes.storageStat;
        setStorageStat({
          blobCount: Number(st.blobCount) || 0,
          totalBytes: Number(st.totalBytes) || 0
        });
      }
    } catch (err) {
      setNotice({ kind: "error", text: `${err instanceof Error ? err.message : String(err)}` });
    } finally {
      setLoading(false);
    }
  }, [invoke]);
  useEffect3(() => {
    void loadSettings();
  }, [loadSettings]);
  const allIssues = useMemo3(() => collectAllConfigIssues(config, draftJsonIssues), [config, draftJsonIssues]);
  const errorCount = useMemo3(() => allIssues.filter((i) => i.severity === "error").length, [allIssues]);
  const defaultProviderId = useMemo3(
    () => config.providerProfiles.find((p) => p.enabled !== false)?.id ?? null,
    [config.providerProfiles]
  );
  const persistConfig = async (rawNextConfig, secretUpdates, deleteSecrets) => {
    const nextConfig = syncDefaultsFromPriority(rawNextConfig);
    const issues = collectAllConfigIssues(nextConfig, draftJsonIssues);
    if (issues.some((i) => i.severity === "error")) {
      setNotice({
        kind: "error",
        text: t("validationFailed", { count: issues.filter((i) => i.severity === "error").length })
      });
      return false;
    }
    setSaving(true);
    setNotice(null);
    try {
      const payload = { config: nextConfig };
      if (secretUpdates && Object.keys(secretUpdates).length > 0) payload.secrets = secretUpdates;
      if (deleteSecrets && deleteSecrets.length > 0) payload.deleteSecrets = deleteSecrets;
      const res = await invoke("draw.config.save", payload) ?? {};
      if (res.ok === false) {
        setNotice({ kind: "error", text: t("validationFailed", { count: errorCount || 1 }) });
        return false;
      }
      const saved = normalizeDrawConfig(res.config ?? nextConfig);
      setConfig(saved);
      if (res.secretStatus) setSecretStatus(normalizeSecretStatus(res.secretStatus));
      setNotice({ kind: "ok", text: t("savedOk") });
      onSaved?.(saved);
      return true;
    } catch (err) {
      setNotice({ kind: "error", text: `${err instanceof Error ? err.message : String(err)}` });
      return false;
    } finally {
      setSaving(false);
    }
  };
  const openEditor = (profile) => {
    setEditingProfileId(profile.id);
    setDraftProfile({
      ...profile,
      models: (profile.models ?? []).map((m) => ({ ...m, capabilities: { ...m.capabilities } }))
    });
    setDraftApiKey("");
    setDraftHeadersText(
      profile.extraHeaders && Object.keys(profile.extraHeaders).length > 0 ? JSON.stringify(profile.extraHeaders, null, 2) : ""
    );
    setDraftComfyText(profile.comfyWorkflowTemplate ?? "");
    setDraftJsonIssues([]);
    setCustomModel(EMPTY_CUSTOM_MODEL);
    setPresetPickerOpen(false);
  };
  const handleAddPreset = (protocol) => {
    const existing = new Set(config.providerProfiles.map((p) => p.id));
    let id = `${protocol}-main`;
    for (let n = 2; existing.has(id); n += 1) id = `${protocol}-${n}`;
    const created = createProfileFromPreset(protocol, { id });
    const nextConfig = syncDefaultsFromPriority({
      ...config,
      providerProfiles: [...config.providerProfiles, created]
    });
    setConfig(nextConfig);
    setPresetPickerOpen(false);
    openEditor(created);
  };
  const handleReorderProviders = (sourceId, targetId) => {
    if (!sourceId || !targetId || sourceId === targetId) return;
    const list = [...config.providerProfiles];
    const fromIdx = list.findIndex((p) => p.id === sourceId);
    const toIdx = list.findIndex((p) => p.id === targetId);
    if (fromIdx === -1 || toIdx === -1) return;
    const [moved] = list.splice(fromIdx, 1);
    list.splice(toIdx, 0, moved);
    const nextConfig = syncDefaultsFromPriority({ ...config, providerProfiles: list });
    setConfig(nextConfig);
    void persistConfig(nextConfig);
  };
  const handleApplyProfileEditor = async () => {
    if (!draftProfile) return;
    const jsonIssues = [];
    let parsedHeaders;
    if (draftHeadersText.trim()) {
      try {
        const raw = JSON.parse(draftHeadersText);
        if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
          jsonIssues.push({
            field: `${draftProfile.id}.extraHeaders`,
            severity: "error",
            message: "\u81EA\u5B9A\u4E49\u8BF7\u6C42\u5934\u5FC5\u987B\u662F JSON \u952E\u503C\u5BF9\u5BF9\u8C61\u3002"
          });
        } else {
          parsedHeaders = {};
          for (const [k, v] of Object.entries(raw)) {
            if (typeof v !== "string") {
              jsonIssues.push({
                field: `${draftProfile.id}.extraHeaders.${k}`,
                severity: "error",
                message: `\u8BF7\u6C42\u5934 "${k}" \u7684\u503C\u5FC5\u987B\u662F\u5B57\u7B26\u4E32\u3002`
              });
            } else {
              parsedHeaders[k] = v;
            }
          }
        }
      } catch (err) {
        jsonIssues.push({
          field: `${draftProfile.id}.extraHeaders`,
          severity: "error",
          message: `\u81EA\u5B9A\u4E49\u8BF7\u6C42\u5934 JSON \u683C\u5F0F\u65E0\u6548\uFF1A${err instanceof Error ? err.message : String(err)}`
        });
      }
    }
    if (draftProfile.protocol === "comfyui-local" && draftComfyText.trim()) {
      try {
        const parsed = JSON.parse(draftComfyText);
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          jsonIssues.push({
            field: `${draftProfile.id}.comfyWorkflowTemplate`,
            severity: "error",
            message: "ComfyUI \u6A21\u677F\u5FC5\u987B\u662F JSON \u5BF9\u8C61\u3002"
          });
        }
      } catch (err) {
        jsonIssues.push({
          field: `${draftProfile.id}.comfyWorkflowTemplate`,
          severity: "error",
          message: `ComfyUI \u6A21\u677F JSON \u683C\u5F0F\u65E0\u6548\uFF1A${err instanceof Error ? err.message : String(err)}`
        });
      }
    }
    setDraftJsonIssues(jsonIssues);
    if (jsonIssues.length > 0) return;
    const updatedProfile = {
      ...draftProfile,
      name: draftProfile.name.trim(),
      baseUrl: draftProfile.baseUrl.trim(),
      extraHeaders: parsedHeaders,
      ...draftProfile.protocol === "comfyui-local" ? { comfyWorkflowTemplate: draftComfyText.trim() || void 0 } : {}
    };
    const nextConfig = {
      ...config,
      providerProfiles: config.providerProfiles.map((p) => p.id === updatedProfile.id ? updatedProfile : p)
    };
    const secretUpdates = draftApiKey.trim() && updatedProfile.secretRef ? { [updatedProfile.secretRef]: draftApiKey.trim() } : void 0;
    const ok = await persistConfig(nextConfig, secretUpdates);
    if (ok) {
      setDraftApiKey("");
      setEditingProfileId(null);
      setDraftProfile(null);
    }
  };
  const handleTestConnectivity = async (profile, keyOverride) => {
    setConnectivity((prev) => ({ ...prev, [profile.id]: { status: "testing" } }));
    try {
      const payload = { profile };
      if (keyOverride?.trim()) payload.apiKeyOverride = keyOverride.trim();
      const res = await invoke("draw.providers.test", payload) ?? {};
      setConnectivity((prev) => ({
        ...prev,
        [profile.id]: {
          status: res.ok ? "ok" : "error",
          latencyMs: typeof res.latencyMs === "number" ? res.latencyMs : void 0,
          message: typeof res.message === "string" ? res.message : res.ok ? "OK" : "Failed"
        }
      }));
    } catch (err) {
      setConnectivity((prev) => ({
        ...prev,
        [profile.id]: { status: "error", message: err instanceof Error ? err.message : String(err) }
      }));
    }
  };
  const handleDeleteProfile = async (profile) => {
    const nextConfig = syncDefaultsFromPriority({
      ...config,
      providerProfiles: config.providerProfiles.filter((p) => p.id !== profile.id)
    });
    setConfirmDeleteId(null);
    if (editingProfileId === profile.id) {
      setEditingProfileId(null);
      setDraftProfile(null);
    }
    await persistConfig(nextConfig, void 0, profile.secretRef ? [profile.secretRef] : void 0);
  };
  const handleClearSecret = async (profile) => {
    if (!profile.secretRef) return;
    setDraftApiKey("");
    await persistConfig(config, void 0, [profile.secretRef]);
  };
  const handleAddCustomModel = () => {
    if (!draftProfile) return;
    const id = customModel.id.trim();
    if (!id || draftProfile.models.some((m) => m.id === id)) return;
    const caps = {
      textToImage: customModel.textToImage,
      imageEdit: customModel.imageEdit,
      maskInpaint: customModel.maskInpaint,
      upscale: customModel.upscale,
      transparentBg: customModel.transparentBg,
      vectorSvg: customModel.vectorSvg,
      supportsSeed: true,
      maxReferenceImages: customModel.imageEdit || customModel.maskInpaint ? 4 : 0,
      maxBatchCount: 4,
      supportedRatios: [...STANDARD_RATIOS],
      supportedResolutions: customModel.upscale ? ["1K", "2K", "4K"] : ["1K", "2K"]
    };
    setDraftProfile({
      ...draftProfile,
      models: [
        ...draftProfile.models,
        { id, label: customModel.label.trim() || id, enabled: true, capabilities: caps }
      ]
    });
    setCustomModel(EMPTY_CUSTOM_MODEL);
  };
  const handleClearThumbs = async () => {
    try {
      const res = await invoke(
        "draw.storage.clearThumbs",
        {}
      );
      if (res?.storageStat) setStorageStat(res.storageStat);
      setNotice({ kind: "ok", text: t("thumbsCleared") });
    } catch (err) {
      setNotice({ kind: "error", text: `${err instanceof Error ? err.message : String(err)}` });
    }
  };
  if (loading) {
    return /* @__PURE__ */ jsx5("div", { className: `settings-page dimo-draw-settings-shell ${embedded ? "is-embedded" : ""}`, children: /* @__PURE__ */ jsx5("div", { className: "settings-content", children: /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-loading", children: t("loadingSettings") }) }) });
  }
  return /* @__PURE__ */ jsx5("div", { className: `settings-page dimo-draw-settings-shell ${embedded ? "is-embedded" : ""}`, children: /* @__PURE__ */ jsxs5("div", { className: "settings-content", children: [
    /* @__PURE__ */ jsxs5("div", { className: "settings-page-header dimo-draw-settings-header", children: [
      /* @__PURE__ */ jsxs5("div", { style: { minWidth: 0 }, children: [
        /* @__PURE__ */ jsx5("h2", { children: t("settingsTitle") }),
        /* @__PURE__ */ jsx5("p", { children: t("settingsSubtitle") })
      ] }),
      /* @__PURE__ */ jsx5(
        "button",
        {
          type: "button",
          disabled: saving,
          onClick: () => void persistConfig(config),
          className: "dimo-draw-btn dimo-draw-btn-primary",
          children: saving ? t("saving") : t("saveAll")
        }
      )
    ] }),
    notice ? /* @__PURE__ */ jsx5("div", { className: `dimo-draw-settings-banner ${notice.kind === "error" ? "is-error" : "is-ok"}`, children: notice.text }) : null,
    allIssues.length > 0 ? /* @__PURE__ */ jsxs5("div", { className: `dimo-draw-settings-banner ${errorCount > 0 ? "is-error" : "is-warn"}`, children: [
      /* @__PURE__ */ jsx5("div", { style: { fontWeight: 600, marginBottom: 4 }, children: t("validationFailed", { count: allIssues.length }) }),
      /* @__PURE__ */ jsx5("ul", { className: "dimo-draw-settings-issue-list", children: allIssues.map((issue, i) => /* @__PURE__ */ jsxs5("li", { children: [
        /* @__PURE__ */ jsxs5("span", { className: "dimo-draw-mono", style: { opacity: 0.85 }, children: [
          "[",
          issue.field,
          "]"
        ] }),
        " ",
        issue.message
      ] }, `${issue.field}-${i}`)) })
    ] }) : null,
    /* @__PURE__ */ jsxs5("div", { className: "settings-sections", children: [
      /* @__PURE__ */ jsxs5("section", { className: "settings-section", children: [
        /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-section-head", children: [
          /* @__PURE__ */ jsxs5("div", { children: [
            /* @__PURE__ */ jsxs5("h3", { children: [
              /* @__PURE__ */ jsx5(SlidersIcon, { size: 15 }),
              /* @__PURE__ */ jsx5("span", { children: t("providersSection") })
            ] }),
            /* @__PURE__ */ jsx5("p", { className: "dimo-draw-tnum", children: t("providersSectionDesc", {
              count: config.providerProfiles.length,
              presets: PROVIDER_PRESETS.length
            }) })
          ] }),
          /* @__PURE__ */ jsxs5(
            "button",
            {
              type: "button",
              onClick: () => setPresetPickerOpen((v) => !v),
              className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
              children: [
                /* @__PURE__ */ jsx5(PlusIcon, { size: 13 }),
                presetPickerOpen ? t("closePicker") : t("addProvider")
              ]
            }
          )
        ] }),
        presetPickerOpen ? /* @__PURE__ */ jsx5("div", { className: "settings-card dimo-draw-settings-card dimo-draw-preset-panel", children: /* @__PURE__ */ jsx5("div", { className: "dimo-draw-preset-grid", children: PROVIDER_PRESETS.map((preset) => /* @__PURE__ */ jsxs5(
          "button",
          {
            type: "button",
            onClick: () => handleAddPreset(preset.protocol),
            className: "dimo-draw-preset-tile",
            children: [
              /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-preset-tile-head", children: [
                /* @__PURE__ */ jsx5("span", { className: "dimo-draw-preset-tile-name", children: preset.name }),
                /* @__PURE__ */ jsx5("span", { className: "dimo-draw-badge dimo-draw-mono", children: preset.protocol })
              ] }),
              /* @__PURE__ */ jsx5("span", { className: "dimo-draw-preset-tile-desc", children: preset.description })
            ]
          },
          preset.protocol
        )) }) }) : null,
        /* @__PURE__ */ jsx5("div", { className: "settings-card dimo-draw-settings-card", children: config.providerProfiles.length === 0 ? /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-empty", children: t("emptyProviders") }) : config.providerProfiles.map((profile) => {
          const sec = secretStatus[profile.id];
          const local = isLocalProtocol(profile.protocol);
          const conn = connectivity[profile.id];
          const isEditing = editingProfileId === profile.id && draftProfile?.id === profile.id;
          const isDefault = profile.id === defaultProviderId;
          const isDragging = draggingProfileId === profile.id;
          const isDragOver = dragOverProfileId === profile.id && draggingProfileId !== profile.id;
          const enabledModelCount = (profile.models ?? []).filter((m) => m.enabled !== false).length;
          const keyBadgeText = local ? t("secretLocal") : sec?.source === "secret" ? t("secretConfigured") : sec?.source === "env" ? t("secretEnv") : t("secretMissing");
          const keyBadgeClass = local || sec?.configured ? "dimo-draw-badge dimo-draw-badge-ok" : "dimo-draw-badge dimo-draw-badge-warn";
          return /* @__PURE__ */ jsxs5(
            "div",
            {
              draggable: !isEditing,
              onDragStart: (e) => {
                if (isEditing) return;
                setDraggingProfileId(profile.id);
                e.dataTransfer.effectAllowed = "move";
                e.dataTransfer.setData("text/plain", profile.id);
              },
              onDragOver: (e) => {
                if (!draggingProfileId || draggingProfileId === profile.id) return;
                e.preventDefault();
                e.dataTransfer.dropEffect = "move";
                if (dragOverProfileId !== profile.id) setDragOverProfileId(profile.id);
              },
              onDragLeave: () => {
                if (dragOverProfileId === profile.id) setDragOverProfileId(null);
              },
              onDrop: (e) => {
                e.preventDefault();
                const src = draggingProfileId || e.dataTransfer.getData("text/plain");
                setDraggingProfileId(null);
                setDragOverProfileId(null);
                if (src && src !== profile.id) handleReorderProviders(src, profile.id);
              },
              onDragEnd: () => {
                setDraggingProfileId(null);
                setDragOverProfileId(null);
              },
              className: `settings-item dimo-draw-settings-item ${isDragging ? "is-dragging" : ""} ${isDragOver ? "is-drag-over" : ""}`,
              children: [
                /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-row", children: [
                  /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-provider-lead", children: [
                    /* @__PURE__ */ jsx5(
                      "span",
                      {
                        className: "dimo-draw-drag-handle",
                        title: t("dragToReorder"),
                        "aria-hidden": "true",
                        children: /* @__PURE__ */ jsx5(GripVerticalIcon, { size: 14 })
                      }
                    ),
                    /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-copy", children: [
                      /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-provider-title-row", children: [
                        /* @__PURE__ */ jsx5("span", { className: "dimo-draw-settings-label", style: { fontWeight: 500 }, children: profile.name }),
                        isDefault ? /* @__PURE__ */ jsx5("span", { className: "dimo-draw-badge dimo-draw-badge-default", children: t("defaultProviderBadge") }) : null,
                        /* @__PURE__ */ jsx5("span", { className: "dimo-draw-badge dimo-draw-mono", children: profile.protocol }),
                        /* @__PURE__ */ jsx5("span", { className: keyBadgeClass, children: keyBadgeText }),
                        enabledModelCount === 0 ? /* @__PURE__ */ jsx5("span", { className: "dimo-draw-badge dimo-draw-badge-warn", children: t("noModelEnabledWarn") }) : null,
                        conn && conn.status !== "idle" ? /* @__PURE__ */ jsx5(
                          "span",
                          {
                            className: `dimo-draw-badge dimo-draw-tnum ${conn.status === "ok" ? "dimo-draw-badge-ok" : conn.status === "error" ? "dimo-draw-badge-danger" : ""}`,
                            title: conn.message,
                            children: conn.status === "testing" ? t("testing") : conn.status === "ok" ? `${conn.latencyMs ?? 0}ms` : conn.message?.slice(0, 26) || "Failed"
                          }
                        ) : null
                      ] }),
                      /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-desc dimo-draw-tnum", children: [
                        t("modelsEnabled", {
                          enabled: enabledModelCount,
                          total: (profile.models ?? []).length
                        }),
                        " \xB7 ",
                        /* @__PURE__ */ jsx5("span", { className: "dimo-draw-mono", children: profile.baseUrl })
                      ] })
                    ] })
                  ] }),
                  /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-provider-actions", children: [
                    /* @__PURE__ */ jsx5(
                      "button",
                      {
                        type: "button",
                        role: "switch",
                        "aria-checked": profile.enabled !== false,
                        "aria-label": profile.name,
                        className: `dimo-draw-switch ${profile.enabled !== false ? "on" : ""}`,
                        onClick: () => {
                          const nextConfig = {
                            ...config,
                            providerProfiles: config.providerProfiles.map(
                              (p) => p.id === profile.id ? { ...p, enabled: p.enabled === false } : p
                            )
                          };
                          setConfig(nextConfig);
                          void persistConfig(nextConfig);
                        }
                      }
                    ),
                    /* @__PURE__ */ jsx5(
                      "button",
                      {
                        type: "button",
                        disabled: conn?.status === "testing",
                        className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                        onClick: () => void handleTestConnectivity(
                          isEditing && draftProfile ? draftProfile : profile,
                          isEditing ? draftApiKey : void 0
                        ),
                        children: conn?.status === "testing" ? t("testing") : t("testConnection")
                      }
                    ),
                    /* @__PURE__ */ jsx5(
                      "button",
                      {
                        type: "button",
                        className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                        onClick: () => isEditing ? (setEditingProfileId(null), setDraftProfile(null)) : openEditor(profile),
                        children: isEditing ? t("collapse") : t("edit")
                      }
                    ),
                    confirmDeleteId === profile.id ? /* @__PURE__ */ jsxs5(Fragment3, { children: [
                      /* @__PURE__ */ jsx5(
                        "button",
                        {
                          type: "button",
                          className: "dimo-draw-btn dimo-draw-btn-danger dimo-draw-btn-sm",
                          onClick: () => void handleDeleteProfile(profile),
                          children: t("confirmDelete")
                        }
                      ),
                      /* @__PURE__ */ jsx5(
                        "button",
                        {
                          type: "button",
                          className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                          onClick: () => setConfirmDeleteId(null),
                          children: t("cancel")
                        }
                      )
                    ] }) : /* @__PURE__ */ jsx5(
                      "button",
                      {
                        type: "button",
                        className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                        "aria-label": t("delete"),
                        onClick: () => setConfirmDeleteId(profile.id),
                        children: /* @__PURE__ */ jsx5(TrashIcon, { size: 13 })
                      }
                    )
                  ] })
                ] }),
                isEditing && draftProfile ? /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-nested", children: [
                  /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-form-grid-2", children: [
                    /* @__PURE__ */ jsxs5("label", { className: "dimo-draw-form-field", children: [
                      /* @__PURE__ */ jsx5("span", { children: t("profileName") }),
                      /* @__PURE__ */ jsx5(
                        "input",
                        {
                          type: "text",
                          className: "dimo-draw-settings-input",
                          value: draftProfile.name,
                          onChange: (e) => setDraftProfile({ ...draftProfile, name: e.target.value })
                        }
                      )
                    ] }),
                    /* @__PURE__ */ jsxs5("label", { className: "dimo-draw-form-field", children: [
                      /* @__PURE__ */ jsx5("span", { children: t("baseUrl") }),
                      /* @__PURE__ */ jsx5(
                        "input",
                        {
                          type: "text",
                          className: "dimo-draw-settings-input dimo-draw-mono",
                          value: draftProfile.baseUrl,
                          onChange: (e) => setDraftProfile({ ...draftProfile, baseUrl: e.target.value })
                        }
                      )
                    ] })
                  ] }),
                  !local ? /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-form-field", children: [
                    /* @__PURE__ */ jsx5("span", { children: t("apiKey") }),
                    /* @__PURE__ */ jsxs5("div", { style: { display: "flex", gap: 8 }, children: [
                      /* @__PURE__ */ jsx5(
                        "input",
                        {
                          type: "password",
                          autoComplete: "new-password",
                          className: "dimo-draw-settings-input dimo-draw-mono",
                          style: { flex: 1 },
                          value: draftApiKey,
                          placeholder: sec?.configured ? t("apiKeyPlaceholderSet") : t("apiKeyPlaceholderEmpty"),
                          onChange: (e) => setDraftApiKey(e.target.value)
                        }
                      ),
                      sec?.source === "secret" ? /* @__PURE__ */ jsx5(
                        "button",
                        {
                          type: "button",
                          className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                          onClick: () => void handleClearSecret(draftProfile),
                          children: t("clearKey")
                        }
                      ) : null
                    ] })
                  ] }) : /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-desc", children: t("localNoKeyHint") }),
                  /* @__PURE__ */ jsxs5("label", { className: "dimo-draw-form-field", children: [
                    /* @__PURE__ */ jsx5("span", { children: t("extraHeaders") }),
                    /* @__PURE__ */ jsx5(
                      "textarea",
                      {
                        rows: 2,
                        className: "dimo-draw-settings-textarea dimo-draw-mono",
                        value: draftHeadersText,
                        placeholder: '{"X-Custom-Header": "value"}',
                        onChange: (e) => setDraftHeadersText(e.target.value)
                      }
                    )
                  ] }),
                  draftProfile.protocol === "comfyui-local" ? /* @__PURE__ */ jsxs5("label", { className: "dimo-draw-form-field", children: [
                    /* @__PURE__ */ jsx5("span", { children: t("comfyTemplate") }),
                    /* @__PURE__ */ jsx5(
                      "textarea",
                      {
                        rows: 3,
                        className: "dimo-draw-settings-textarea dimo-draw-mono",
                        value: draftComfyText,
                        placeholder: '{"3":{"class_type":"KSampler","inputs":{"seed":"{{seed}}"}}}',
                        onChange: (e) => setDraftComfyText(e.target.value)
                      }
                    )
                  ] }) : null,
                  /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-form-field", children: [
                    /* @__PURE__ */ jsx5("span", { children: t("modelList") }),
                    /* @__PURE__ */ jsx5("div", { className: "dimo-draw-model-list", children: draftProfile.models.map((m) => /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-model-row", children: [
                      /* @__PURE__ */ jsxs5("div", { style: { minWidth: 0 }, children: [
                        /* @__PURE__ */ jsx5("div", { style: { fontSize: 12, fontWeight: 500 }, children: m.label }),
                        /* @__PURE__ */ jsx5("div", { className: "dimo-draw-mono", style: { fontSize: 10, opacity: 0.72 }, children: m.id })
                      ] }),
                      /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-model-caps", children: [
                        CAP_LABELS.filter(([k]) => Boolean(m.capabilities?.[k])).map(([k, zh, en]) => /* @__PURE__ */ jsx5("span", { className: "dimo-draw-badge", children: locale === "en" ? en : zh }, k)),
                        /* @__PURE__ */ jsx5(
                          "button",
                          {
                            type: "button",
                            role: "switch",
                            "aria-checked": m.enabled !== false,
                            className: `dimo-draw-switch ${m.enabled !== false ? "on" : ""}`,
                            onClick: () => setDraftProfile({
                              ...draftProfile,
                              models: draftProfile.models.map(
                                (x) => x.id === m.id ? { ...x, enabled: x.enabled === false } : x
                              )
                            })
                          }
                        )
                      ] })
                    ] }, m.id)) })
                  ] }),
                  /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-custom-model-box", children: [
                    /* @__PURE__ */ jsx5("div", { style: { fontSize: 11, fontWeight: 600 }, children: t("addCustomModel") }),
                    /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-form-grid-2", children: [
                      /* @__PURE__ */ jsx5(
                        "input",
                        {
                          type: "text",
                          className: "dimo-draw-settings-input dimo-draw-mono",
                          placeholder: t("customModelId"),
                          value: customModel.id,
                          onChange: (e) => setCustomModel({ ...customModel, id: e.target.value })
                        }
                      ),
                      /* @__PURE__ */ jsx5(
                        "input",
                        {
                          type: "text",
                          className: "dimo-draw-settings-input",
                          placeholder: t("customModelLabel"),
                          value: customModel.label,
                          onChange: (e) => setCustomModel({ ...customModel, label: e.target.value })
                        }
                      )
                    ] }),
                    /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-cap-checks", children: [
                      CAP_LABELS.map(([key, zh, en]) => /* @__PURE__ */ jsx5(
                        TahoeCheckbox,
                        {
                          checked: customModel[key],
                          label: locale === "en" ? en : zh,
                          onChange: (checked) => setCustomModel({ ...customModel, [key]: checked })
                        },
                        key
                      )),
                      /* @__PURE__ */ jsxs5(
                        "button",
                        {
                          type: "button",
                          className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                          style: { marginLeft: "auto" },
                          onClick: handleAddCustomModel,
                          children: [
                            /* @__PURE__ */ jsx5(PlusIcon, { size: 12 }),
                            t("addModelBtn")
                          ]
                        }
                      )
                    ] })
                  ] }),
                  /* @__PURE__ */ jsxs5("div", { style: { display: "flex", justifyContent: "flex-end", gap: 8 }, children: [
                    /* @__PURE__ */ jsx5(
                      "button",
                      {
                        type: "button",
                        className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                        onClick: () => {
                          setEditingProfileId(null);
                          setDraftProfile(null);
                          setDraftJsonIssues([]);
                        },
                        children: t("cancel")
                      }
                    ),
                    /* @__PURE__ */ jsx5(
                      "button",
                      {
                        type: "button",
                        disabled: saving,
                        className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                        onClick: () => void handleApplyProfileEditor(),
                        children: saving ? t("saving") : t("saveAll")
                      }
                    )
                  ] })
                ] }) : null
              ]
            },
            profile.id
          );
        }) })
      ] }),
      /* @__PURE__ */ jsxs5("section", { className: "settings-section", children: [
        /* @__PURE__ */ jsx5("div", { className: "dimo-draw-section-head", children: /* @__PURE__ */ jsxs5("div", { children: [
          /* @__PURE__ */ jsxs5("h3", { children: [
            /* @__PURE__ */ jsx5(SettingsIcon, { size: 15 }),
            /* @__PURE__ */ jsx5("span", { children: t("runtimeSection") })
          ] }),
          /* @__PURE__ */ jsx5("p", { children: t("runtimeSectionDesc") })
        ] }) }),
        /* @__PURE__ */ jsxs5("div", { className: "settings-card dimo-draw-settings-card", children: [
          /* @__PURE__ */ jsx5("div", { className: "settings-item dimo-draw-settings-item", children: /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-row", children: [
            /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-copy", children: [
              /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-label", children: t("maxConcurrency") }),
              /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-desc", children: t("maxConcurrencyDesc") })
            ] }),
            /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-range-control", children: [
              /* @__PURE__ */ jsx5(
                TahoeSlider,
                {
                  min: 1,
                  max: 8,
                  step: 1,
                  ariaLabel: t("maxConcurrency"),
                  value: config.maxConcurrency,
                  onChange: (val) => setConfig((c) => ({ ...c, maxConcurrency: val }))
                }
              ),
              /* @__PURE__ */ jsx5("span", { className: "dimo-draw-tnum dimo-draw-range-val", children: config.maxConcurrency })
            ] })
          ] }) }),
          /* @__PURE__ */ jsx5("div", { className: "settings-item dimo-draw-settings-item", children: /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-row", children: [
            /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-copy", children: [
              /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-label", children: t("requestTimeout") }),
              /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-desc", children: t("requestTimeoutDesc") })
            ] }),
            /* @__PURE__ */ jsx5(
              "input",
              {
                type: "number",
                min: 15,
                max: 600,
                "aria-label": t("requestTimeout"),
                className: "dimo-draw-settings-input dimo-draw-tnum",
                style: { width: 120 },
                value: config.requestTimeoutSec,
                onChange: (e) => setConfig((c) => ({ ...c, requestTimeoutSec: Number(e.target.value) || 120 }))
              }
            )
          ] }) }),
          /* @__PURE__ */ jsx5("div", { className: "settings-item dimo-draw-settings-item", children: /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-row", children: [
            /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-copy", children: [
              /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-label", children: t("exportDir") }),
              /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-desc", children: t("exportDirDesc") })
            ] }),
            /* @__PURE__ */ jsx5(
              "input",
              {
                type: "text",
                "aria-label": t("exportDir"),
                className: "dimo-draw-settings-input dimo-draw-mono",
                style: { width: 220 },
                value: config.defaultExportDir,
                onChange: (e) => setConfig((c) => ({ ...c, defaultExportDir: e.target.value }))
              }
            )
          ] }) }),
          storageStat ? /* @__PURE__ */ jsx5("div", { className: "settings-item dimo-draw-settings-item", children: /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-row", children: [
            /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-copy", children: [
              /* @__PURE__ */ jsx5("div", { className: "dimo-draw-settings-label", children: t("storageUsage") }),
              /* @__PURE__ */ jsxs5("div", { className: "dimo-draw-settings-desc dimo-draw-tnum", children: [
                storageStat.blobCount,
                " files \xB7 ",
                formatBytes(storageStat.totalBytes),
                " \xB7 ~/.dimo/plugin-data/dimo.draw/"
              ] })
            ] }),
            /* @__PURE__ */ jsxs5(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                onClick: () => void handleClearThumbs(),
                children: [
                  /* @__PURE__ */ jsx5(RefreshIcon, { size: 12 }),
                  t("clearThumbs")
                ]
              }
            )
          ] }) }) : null
        ] })
      ] })
    ] })
  ] }) });
}

// plugins/draw/src/components/SkillsView.tsx
import { useMemo as useMemo4, useState as useState7 } from "react";

// plugins/draw/src/components/SkillPackagePage.tsx
import { useCallback as useCallback2, useEffect as useEffect4, useState as useState6 } from "react";
import { jsx as jsx6, jsxs as jsxs6 } from "react/jsx-runtime";
function formatFileSize(bytes) {
  if (!Number.isFinite(bytes) || bytes < 1024) return `${Math.max(0, Math.round(bytes || 0))} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}
function SkillPackagePage({
  skill,
  invoke,
  onBack,
  onInsertSkillToSession,
  onSkillUpdated,
  onNotify
}) {
  const [currentSkill, setCurrentSkill] = useState6(skill);
  const [rootPath, setRootPath] = useState6(`plugin-private://dimo.draw/skills/${skill.id}/`);
  const [files, setFiles] = useState6([]);
  const [selectedPath, setSelectedPath] = useState6("SKILL.md");
  const [fileContent, setFileContent] = useState6("");
  const [savedContent, setSavedContent] = useState6("");
  const [fileIsBinary, setFileIsBinary] = useState6(false);
  const [fileDataUrl, setFileDataUrl] = useState6(null);
  const [loadingList, setLoadingList] = useState6(true);
  const [loadingFile, setLoadingFile] = useState6(false);
  const [saving, setSaving] = useState6(false);
  const [creatingFile, setCreatingFile] = useState6(false);
  const [newFilePath, setNewFilePath] = useState6("");
  const [confirmDeletePath, setConfirmDeletePath] = useState6(null);
  const isDirty = !fileIsBinary && fileContent !== savedContent;
  const openFile = useCallback2(
    async (relPath) => {
      setLoadingFile(true);
      setSelectedPath(relPath);
      setConfirmDeletePath(null);
      try {
        const res = await invoke("draw.skills.package.readFile", { id: skill.id, path: relPath });
        const binary = Boolean(res?.isBinary);
        setFileIsBinary(binary);
        setFileDataUrl(res?.dataUrl ?? null);
        const text = binary ? "" : String(res?.content ?? "");
        setFileContent(text);
        setSavedContent(text);
      } catch (err) {
        onNotify?.(
          `\u8BFB\u53D6\u6587\u4EF6\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`,
          "error"
        );
      } finally {
        setLoadingFile(false);
      }
    },
    [invoke, onNotify, skill.id]
  );
  const loadPackage = useCallback2(async () => {
    setLoadingList(true);
    try {
      const res = await invoke("draw.skills.package.list", { id: skill.id });
      if (res?.skill) setCurrentSkill(res.skill);
      if (res?.rootPath) setRootPath(res.rootPath);
      const list = Array.isArray(res?.files) ? res.files : [];
      setFiles(list);
      const initial = list.find((f) => f.path === "SKILL.md")?.path ?? list[0]?.path;
      if (initial) {
        await openFile(initial);
      }
    } catch (err) {
      onNotify?.(
        `\u52A0\u8F7D\u6280\u80FD\u5185\u5BB9\u5305\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`,
        "error"
      );
    } finally {
      setLoadingList(false);
    }
  }, [invoke, onNotify, openFile, skill.id]);
  useEffect4(() => {
    void loadPackage();
  }, [loadPackage]);
  const handleSaveFile = useCallback2(async () => {
    if (!selectedPath || fileIsBinary || saving) return;
    setSaving(true);
    try {
      const res = await invoke("draw.skills.package.writeFile", {
        id: skill.id,
        path: selectedPath,
        content: fileContent
      });
      setSavedContent(fileContent);
      if (Array.isArray(res?.files)) setFiles(res.files);
      if (res?.skill) {
        setCurrentSkill(res.skill);
        onSkillUpdated(res.skill);
      }
      onNotify?.(`\u5DF2\u4FDD\u5B58 ${selectedPath}`);
    } catch (err) {
      onNotify?.(
        `\u4FDD\u5B58\u6587\u4EF6\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`,
        "error"
      );
    } finally {
      setSaving(false);
    }
  }, [fileContent, fileIsBinary, invoke, onNotify, onSkillUpdated, saving, selectedPath, skill.id]);
  useEffect4(() => {
    const onKeyDown = (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void handleSaveFile();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleSaveFile]);
  const handleCreateFile = async () => {
    const clean = newFilePath.trim().replace(/\\/g, "/").replace(/^\/+/, "");
    if (!clean) return;
    setSaving(true);
    try {
      const starter = clean.endsWith(".json") ? "{\n  \n}\n" : `# ${clean.split("/").pop()?.replace(/\.[^.]+$/, "") || "\u65B0\u89C4\u5219"}

`;
      const res = await invoke("draw.skills.package.writeFile", {
        id: skill.id,
        path: clean,
        content: starter
      });
      if (Array.isArray(res?.files)) setFiles(res.files);
      setCreatingFile(false);
      setNewFilePath("");
      await openFile(clean);
      onNotify?.(`\u5DF2\u521B\u5EFA\u6587\u4EF6 ${clean}`);
    } catch (err) {
      onNotify?.(
        `\u521B\u5EFA\u6587\u4EF6\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`,
        "error"
      );
    } finally {
      setSaving(false);
    }
  };
  const handleDeleteFile = async (relPath) => {
    if (relPath === "SKILL.md") return;
    try {
      const res = await invoke(
        "draw.skills.package.deleteFile",
        { id: skill.id, path: relPath }
      );
      const nextFiles = Array.isArray(res?.files) ? res.files : files.filter((f) => f.path !== relPath);
      setFiles(nextFiles);
      setConfirmDeletePath(null);
      if (selectedPath === relPath) {
        const fallback = nextFiles.find((f) => f.path === "SKILL.md")?.path ?? nextFiles[0]?.path;
        if (fallback) await openFile(fallback);
      }
      onNotify?.(`\u5DF2\u5220\u9664 ${relPath}`);
    } catch (err) {
      onNotify?.(
        `\u5220\u9664\u6587\u4EF6\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`,
        "error"
      );
    }
  };
  return /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-page", children: [
    /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-header", children: [
      /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-head-left", children: [
        /* @__PURE__ */ jsx6(
          "button",
          {
            type: "button",
            className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
            onClick: onBack,
            children: "\u2190 \u8FD4\u56DE\u6280\u80FD\u5E93"
          }
        ),
        /* @__PURE__ */ jsxs6("span", { className: "dimo-draw-skill-token", children: [
          /* @__PURE__ */ jsx6(SparklesIcon, { size: 11 }),
          /* @__PURE__ */ jsxs6("span", { children: [
            "$",
            currentSkill.name
          ] })
        ] }),
        /* @__PURE__ */ jsx6("span", { className: "dimo-draw-badge", children: currentSkill.category }),
        /* @__PURE__ */ jsx6("span", { className: "dimo-draw-mono dimo-draw-skill-pkg-root", title: rootPath, children: rootPath })
      ] }),
      /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-toolbar-group", children: [
        /* @__PURE__ */ jsx6(
          "button",
          {
            type: "button",
            className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
            onClick: () => onInsertSkillToSession(currentSkill),
            children: "+ \u63D2\u5165\u5230\u5F53\u524D\u4F1A\u8BDD"
          }
        ),
        /* @__PURE__ */ jsx6(
          "button",
          {
            type: "button",
            disabled: saving || fileIsBinary || !isDirty,
            className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
            onClick: () => void handleSaveFile(),
            children: saving ? "\u4FDD\u5B58\u4E2D\u2026" : isDirty ? "\u4FDD\u5B58\u4FEE\u6539" : "\u5DF2\u4FDD\u5B58"
          }
        )
      ] })
    ] }),
    /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-body", children: [
      /* @__PURE__ */ jsxs6("aside", { className: "dimo-draw-skill-pkg-tree", "aria-label": "\u6280\u80FD\u5185\u5BB9\u5305\u6587\u4EF6\u5217\u8868", children: [
        /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-tree-head", children: [
          /* @__PURE__ */ jsxs6("span", { className: "dimo-draw-tnum", children: [
            "\u5185\u5BB9\u5305\u6587\u4EF6 (",
            files.length,
            ")"
          ] }),
          /* @__PURE__ */ jsxs6(
            "button",
            {
              type: "button",
              className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
              onClick: () => setCreatingFile((v) => !v),
              title: "\u65B0\u5EFA\u6587\u4EF6",
              children: [
                /* @__PURE__ */ jsx6(PlusIcon, { size: 12 }),
                "\u65B0\u5EFA"
              ]
            }
          )
        ] }),
        creatingFile ? /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-newfile", children: [
          /* @__PURE__ */ jsx6(
            "input",
            {
              type: "text",
              autoFocus: true,
              className: "dimo-draw-input dimo-draw-mono",
              placeholder: "references/palette.md",
              value: newFilePath,
              onChange: (e) => setNewFilePath(e.target.value),
              onKeyDown: (e) => {
                if (e.key === "Enter") void handleCreateFile();
                if (e.key === "Escape") {
                  setCreatingFile(false);
                  setNewFilePath("");
                }
              }
            }
          ),
          /* @__PURE__ */ jsxs6("div", { style: { display: "flex", justifyContent: "flex-end", gap: 4 }, children: [
            /* @__PURE__ */ jsx6(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
                onClick: () => {
                  setCreatingFile(false);
                  setNewFilePath("");
                },
                children: /* @__PURE__ */ jsx6(XIcon, { size: 11 })
              }
            ),
            /* @__PURE__ */ jsx6(
              "button",
              {
                type: "button",
                disabled: !newFilePath.trim() || saving,
                className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-xs",
                onClick: () => void handleCreateFile(),
                children: "\u521B\u5EFA"
              }
            )
          ] })
        ] }) : null,
        loadingList ? /* @__PURE__ */ jsx6("div", { className: "dimo-draw-skill-pkg-empty", children: "\u6B63\u5728\u8BFB\u53D6\u6280\u80FD\u5305\u2026" }) : /* @__PURE__ */ jsx6("div", { className: "dimo-draw-skill-pkg-file-list", children: files.map((entry) => {
          const active = entry.path === selectedPath;
          const isPrimary = entry.path === "SKILL.md";
          const confirming = confirmDeletePath === entry.path;
          return /* @__PURE__ */ jsxs6(
            "div",
            {
              className: `dimo-draw-skill-pkg-file-row ${active ? "active" : ""}`,
              onClick: () => {
                if (entry.path !== selectedPath) void openFile(entry.path);
              },
              children: [
                /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-file-meta", children: [
                  /* @__PURE__ */ jsx6("span", { className: "dimo-draw-mono dimo-draw-skill-pkg-file-path", title: entry.path, children: entry.path }),
                  /* @__PURE__ */ jsx6("span", { className: "dimo-draw-skill-pkg-file-size dimo-draw-tnum", children: formatFileSize(entry.size) })
                ] }),
                !isPrimary ? /* @__PURE__ */ jsx6(
                  "div",
                  {
                    className: "dimo-draw-skill-pkg-file-actions",
                    onClick: (e) => e.stopPropagation(),
                    children: confirming ? /* @__PURE__ */ jsx6(
                      "button",
                      {
                        type: "button",
                        className: "dimo-draw-btn dimo-draw-btn-danger dimo-draw-btn-xs",
                        onClick: () => void handleDeleteFile(entry.path),
                        children: "\u786E\u8BA4"
                      }
                    ) : /* @__PURE__ */ jsx6(
                      "button",
                      {
                        type: "button",
                        className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
                        "aria-label": `\u5220\u9664 ${entry.path}`,
                        onClick: () => setConfirmDeletePath(entry.path),
                        children: /* @__PURE__ */ jsx6(TrashIcon, { size: 11 })
                      }
                    )
                  }
                ) : null
              ]
            },
            entry.path
          );
        }) })
      ] }),
      /* @__PURE__ */ jsxs6("section", { className: "dimo-draw-skill-pkg-editor-pane", children: [
        /* @__PURE__ */ jsxs6("div", { className: "dimo-draw-skill-pkg-editor-bar", children: [
          /* @__PURE__ */ jsx6("span", { className: "dimo-draw-mono", style: { fontSize: 12, fontWeight: 500 }, children: selectedPath }),
          isDirty ? /* @__PURE__ */ jsx6("span", { className: "dimo-draw-badge dimo-draw-badge-warn", children: "\u672A\u4FDD\u5B58 \xB7 Ctrl+S" }) : null
        ] }),
        loadingFile ? /* @__PURE__ */ jsx6("div", { className: "dimo-draw-skill-pkg-empty", children: "\u6B63\u5728\u52A0\u8F7D\u6587\u4EF6\u5185\u5BB9\u2026" }) : fileIsBinary ? /* @__PURE__ */ jsx6("div", { className: "dimo-draw-skill-pkg-binary", children: fileDataUrl ? /* @__PURE__ */ jsx6("img", { src: fileDataUrl, alt: selectedPath }) : /* @__PURE__ */ jsx6("span", { children: "\u4E8C\u8FDB\u5236\u6587\u4EF6\u6682\u4E0D\u652F\u6301\u6587\u672C\u7F16\u8F91" }) }) : /* @__PURE__ */ jsx6(
          "textarea",
          {
            className: "dimo-draw-skill-pkg-textarea dimo-draw-mono",
            value: fileContent,
            spellCheck: false,
            "aria-label": `\u7F16\u8F91 ${selectedPath}`,
            onChange: (e) => setFileContent(e.target.value)
          }
        )
      ] })
    ] })
  ] });
}

// plugins/draw/src/components/SkillsView.tsx
import { Fragment as Fragment4, jsx as jsx7, jsxs as jsxs7 } from "react/jsx-runtime";
var SKILL_CATEGORIES = [
  "\u6784\u56FE\u89C4\u5219",
  "\u8272\u8C03\u89C4\u8303",
  "\u56FE\u5C42\u89C4\u5219",
  "\u5149\u5F71\u6750\u8D28",
  "\u98CE\u683C\u89C4\u8303"
];
function getSkillRuleBody(skill) {
  return String(skill.rule ?? skill.rules ?? skill.summary ?? "").trim();
}
function normalizeCategoryBucket(rawCategory) {
  const c = (rawCategory || "").trim();
  if (c.includes("\u6784\u56FE")) return "\u6784\u56FE\u89C4\u5219";
  if (c.includes("\u8272") || c.includes("\u8C03")) return "\u8272\u8C03\u89C4\u8303";
  if (c.includes("\u56FE\u5C42") || c.includes("\u666F\u6DF1")) return "\u56FE\u5C42\u89C4\u5219";
  if (c.includes("\u5149") || c.includes("\u6750\u8D28")) return "\u5149\u5F71\u6750\u8D28";
  return "\u98CE\u683C\u89C4\u8303";
}
function SkillsView({
  skills,
  activeDraftSkillIds = [],
  invoke,
  onSaveSkill,
  onSkillUpdated,
  onDeleteSkill,
  onInsertSkillToSession,
  onNotify
}) {
  const [inspectSkillId, setInspectSkillId] = useState7(null);
  const [categoryFilter, setCategoryFilter] = useState7("\u5168\u90E8");
  const [editorMode, setEditorMode] = useState7("closed");
  const [editingId, setEditingId] = useState7(void 0);
  const [nameInput, setNameInput] = useState7("");
  const [categoryInput, setCategoryInput] = useState7("\u6784\u56FE\u89C4\u5219");
  const [ruleInput, setRuleInput] = useState7("");
  const [saving, setSaving] = useState7(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState7(null);
  const visibleSkills = useMemo4(() => {
    if (categoryFilter === "\u5168\u90E8") return skills;
    return skills.filter(
      (sk) => sk.category === categoryFilter || normalizeCategoryBucket(sk.category) === categoryFilter
    );
  }, [skills, categoryFilter]);
  const openCreate = () => {
    setEditingId(void 0);
    setNameInput("");
    setCategoryInput("\u6784\u56FE\u89C4\u5219");
    setRuleInput("");
    setEditorMode("create");
  };
  const openEdit = (sk) => {
    setEditingId(sk.id);
    setNameInput(sk.name);
    setCategoryInput(
      SKILL_CATEGORIES.includes(sk.category) ? sk.category : normalizeCategoryBucket(sk.category)
    );
    setRuleInput(getSkillRuleBody(sk));
    setEditorMode("edit");
  };
  const handleSave = async () => {
    const name = nameInput.trim();
    const rule = ruleInput.trim();
    if (!name || !rule) return;
    setSaving(true);
    try {
      await onSaveSkill({
        id: editingId,
        name,
        category: categoryInput,
        rule
      });
      setEditorMode("closed");
    } finally {
      setSaving(false);
    }
  };
  const inspectSkill = useMemo4(
    () => inspectSkillId ? skills.find((s) => s.id === inspectSkillId) ?? null : null,
    [inspectSkillId, skills]
  );
  if (inspectSkill) {
    return /* @__PURE__ */ jsx7(
      SkillPackagePage,
      {
        skill: inspectSkill,
        invoke,
        onBack: () => setInspectSkillId(null),
        onInsertSkillToSession,
        onSkillUpdated: (updated) => onSkillUpdated?.(updated),
        onNotify
      }
    );
  }
  return /* @__PURE__ */ jsxs7(
    "div",
    {
      className: "dimo-draw-page-scroll",
      style: {
        flex: 1,
        overflowY: "auto",
        padding: "20px 24px",
        background: "var(--surface-page, var(--background))",
        color: "var(--text-strong, var(--foreground))"
      },
      children: [
        /* @__PURE__ */ jsxs7(
          "div",
          {
            style: {
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "12px",
              flexWrap: "wrap",
              marginBottom: "14px"
            },
            children: [
              /* @__PURE__ */ jsxs7("div", { children: [
                /* @__PURE__ */ jsx7("div", { style: { fontSize: "16px", fontWeight: 600, letterSpacing: "-0.01em" }, children: "\u7ED8\u56FE\u6280\u80FD\u5E93" }),
                /* @__PURE__ */ jsx7(
                  "div",
                  {
                    style: {
                      fontSize: "12px",
                      color: "var(--text-muted, var(--muted-foreground))",
                      marginTop: "2px"
                    },
                    children: "\u7BA1\u7406\u6784\u56FE\u3001\u8272\u8C03\u3001\u56FE\u5C42\u4E0E\u5E03\u5149\u89C4\u5219\uFF0C\u5728\u753B\u5BA4\u4F1A\u8BDD\u4E2D\u4EE5 $\u6280\u80FD\u540D Token \u6309\u9700\u6CE8\u5165"
                  }
                )
              ] }),
              /* @__PURE__ */ jsx7(
                "button",
                {
                  type: "button",
                  onClick: openCreate,
                  style: {
                    height: "30px",
                    padding: "0 12px",
                    borderRadius: "10px",
                    border: "none",
                    background: "var(--ink-primary, var(--primary, #1B1B1B))",
                    color: "var(--ink-primary-fg, var(--primary-foreground, #ffffff))",
                    fontSize: "12px",
                    fontWeight: 500,
                    cursor: "pointer"
                  },
                  children: "+ \u65B0\u5EFA\u7ED8\u56FE\u6280\u80FD"
                }
              )
            ]
          }
        ),
        /* @__PURE__ */ jsxs7(
          "div",
          {
            style: {
              padding: "9px 13px",
              borderRadius: "10px",
              background: "var(--surface-frame, var(--muted, #f4f4f4))",
              fontSize: "12px",
              color: "var(--text-muted, var(--muted-foreground))",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "10px",
              flexWrap: "wrap",
              marginBottom: "14px"
            },
            children: [
              /* @__PURE__ */ jsxs7("span", { children: [
                "\u9694\u79BB\u4F5C\u7528\u57DF\uFF1A",
                /* @__PURE__ */ jsx7(
                  "code",
                  {
                    style: {
                      fontFamily: "var(--font-mono, ui-monospace, monospace)",
                      fontWeight: 600,
                      color: "var(--text-strong, var(--foreground))",
                      marginLeft: "4px"
                    },
                    children: "plugin-private://dimo.draw/skills/"
                  }
                ),
                /* @__PURE__ */ jsx7("span", { style: { marginLeft: "6px" }, children: "\xB7 \u4EC5\u5BF9\u7ED8\u56FE\u63D2\u4EF6\u4F1A\u8BDD\u53EF\u89C1\uFF0C\u4E0D\u5199\u5165\u5168\u5C40 Skill \u76EE\u5F55" })
              ] }),
              /* @__PURE__ */ jsx7(
                "span",
                {
                  style: {
                    height: "20px",
                    padding: "0 8px",
                    borderRadius: "9999px",
                    fontSize: "10px",
                    fontWeight: 500,
                    background: "var(--status-success-bg, rgba(134,179,0,0.14))",
                    color: "var(--status-success-text, #445c00)",
                    display: "inline-flex",
                    alignItems: "center"
                  },
                  children: "\u4E0E\u5168\u5C40 Skill \u5B8C\u5168\u9694\u79BB"
                }
              )
            ]
          }
        ),
        /* @__PURE__ */ jsx7("div", { style: { display: "flex", flexWrap: "wrap", gap: "6px", marginBottom: "14px" }, children: ["\u5168\u90E8", ...SKILL_CATEGORIES].map((cat) => {
          const active = categoryFilter === cat;
          return /* @__PURE__ */ jsx7(
            "button",
            {
              type: "button",
              onClick: () => setCategoryFilter(cat),
              style: {
                height: "26px",
                padding: "0 10px",
                borderRadius: "9999px",
                border: "1px solid var(--border-subtle, var(--border))",
                background: active ? "var(--ink-primary, var(--primary, #1B1B1B))" : "var(--surface-raised, var(--card))",
                color: active ? "var(--ink-primary-fg, var(--primary-foreground, #ffffff))" : "var(--text-muted, var(--muted-foreground))",
                fontSize: "11px",
                fontWeight: 500,
                cursor: "pointer"
              },
              children: cat
            },
            cat
          );
        }) }),
        editorMode !== "closed" ? /* @__PURE__ */ jsxs7(
          "div",
          {
            style: {
              marginBottom: "16px",
              padding: "16px",
              borderRadius: "12px",
              border: "1px solid var(--border-strong, var(--border))",
              background: "var(--surface-card, var(--card))",
              display: "flex",
              flexDirection: "column",
              gap: "11px"
            },
            children: [
              /* @__PURE__ */ jsxs7("div", { style: { display: "flex", justifyContent: "space-between", alignItems: "center" }, children: [
                /* @__PURE__ */ jsx7("span", { style: { fontSize: "13px", fontWeight: 600 }, children: editorMode === "create" ? "\u65B0\u5EFA\u79C1\u57DF\u7ED8\u56FE\u6280\u80FD" : "\u7F16\u8F91\u79C1\u57DF\u7ED8\u56FE\u6280\u80FD" }),
                nameInput.trim() ? /* @__PURE__ */ jsxs7(
                  "span",
                  {
                    style: {
                      height: "20px",
                      padding: "0 7px",
                      borderRadius: "6px",
                      background: "var(--token-skill-bg, rgba(22,163,74,0.11))",
                      border: "1px solid var(--token-skill-border, rgba(22,163,74,0.24))",
                      color: "var(--token-skill-fg, #15803d)",
                      fontSize: "11px",
                      fontWeight: 500,
                      display: "inline-flex",
                      alignItems: "center"
                    },
                    children: [
                      "$",
                      nameInput.trim()
                    ]
                  }
                ) : null
              ] }),
              /* @__PURE__ */ jsxs7("div", { style: { display: "grid", gridTemplateColumns: "2fr 1fr", gap: "10px" }, children: [
                /* @__PURE__ */ jsxs7("label", { style: { display: "flex", flexDirection: "column", gap: "4px", fontSize: "11px", color: "var(--text-muted, var(--muted-foreground))" }, children: [
                  "\u6280\u80FD\u540D\u79F0\uFF08\u7528\u4F5C $Token \u6807\u8BC6\uFF09",
                  /* @__PURE__ */ jsx7(
                    "input",
                    {
                      type: "text",
                      value: nameInput,
                      onChange: (e) => setNameInput(e.target.value),
                      placeholder: "\u4F8B\u5982\uFF1A\u6781\u7B80\u745E\u58EB\u6784\u56FE",
                      style: {
                        height: "32px",
                        padding: "0 10px",
                        borderRadius: "8px",
                        border: "1px solid var(--border-subtle, var(--border))",
                        background: "var(--surface-raised, var(--card))",
                        color: "var(--text-strong, var(--foreground))",
                        fontSize: "12px"
                      }
                    }
                  )
                ] }),
                /* @__PURE__ */ jsxs7("div", { style: { display: "flex", flexDirection: "column", gap: "4px", fontSize: "11px", color: "var(--text-muted, var(--muted-foreground))" }, children: [
                  /* @__PURE__ */ jsx7("span", { children: "\u89C4\u5219\u5206\u7C7B" }),
                  /* @__PURE__ */ jsx7(
                    TahoeSelect,
                    {
                      value: categoryInput,
                      ariaLabel: "\u89C4\u5219\u5206\u7C7B",
                      options: SKILL_CATEGORIES.map((cat) => ({ value: cat, label: cat })),
                      onChange: setCategoryInput
                    }
                  )
                ] })
              ] }),
              /* @__PURE__ */ jsxs7("label", { style: { display: "flex", flexDirection: "column", gap: "4px", fontSize: "11px", color: "var(--text-muted, var(--muted-foreground))" }, children: [
                "Markdown \u7ED8\u56FE\u89C4\u5219\u6B63\u6587\uFF08\u751F\u56FE\u65F6\u81EA\u52A8\u7F16\u8BD1\u6CE8\u5165\u63D0\u793A\u8BCD\uFF09",
                /* @__PURE__ */ jsx7(
                  "textarea",
                  {
                    value: ruleInput,
                    onChange: (e) => setRuleInput(e.target.value),
                    rows: 5,
                    placeholder: "- \u91C7\u7528 12 \u5217\u745E\u58EB\u7F51\u683C\u5BF9\u9F50\u4E3B\u4F53\uFF0C\u4FDD\u7559\u81F3\u5C11 35% \u7559\u767D\n- \u675C\u7EDD\u9713\u8679\u5149\u6655\u548C\u591A\u4F59\u88C5\u9970\u5143\u7D20",
                    style: {
                      padding: "9px 10px",
                      borderRadius: "8px",
                      border: "1px solid var(--border-subtle, var(--border))",
                      background: "var(--surface-raised, var(--card))",
                      color: "var(--text-strong, var(--foreground))",
                      fontFamily: "var(--font-mono, ui-monospace, monospace)",
                      fontSize: "12px",
                      lineHeight: 1.5,
                      resize: "vertical"
                    }
                  }
                )
              ] }),
              /* @__PURE__ */ jsxs7("div", { style: { display: "flex", justifyContent: "flex-end", gap: "8px" }, children: [
                /* @__PURE__ */ jsx7(
                  "button",
                  {
                    type: "button",
                    onClick: () => setEditorMode("closed"),
                    style: {
                      height: "30px",
                      padding: "0 12px",
                      borderRadius: "8px",
                      border: "1px solid var(--border-subtle, var(--border))",
                      background: "transparent",
                      color: "var(--text-muted, var(--muted-foreground))",
                      fontSize: "12px",
                      cursor: "pointer"
                    },
                    children: "\u53D6\u6D88"
                  }
                ),
                /* @__PURE__ */ jsx7(
                  "button",
                  {
                    type: "button",
                    disabled: saving || !nameInput.trim() || !ruleInput.trim(),
                    onClick: () => void handleSave(),
                    style: {
                      height: "30px",
                      padding: "0 14px",
                      borderRadius: "8px",
                      border: "none",
                      background: "var(--ink-primary, var(--primary, #1B1B1B))",
                      color: "var(--ink-primary-fg, var(--primary-foreground, #ffffff))",
                      fontSize: "12px",
                      fontWeight: 500,
                      cursor: "pointer",
                      opacity: saving || !nameInput.trim() || !ruleInput.trim() ? 0.55 : 1
                    },
                    children: saving ? "\u4FDD\u5B58\u4E2D\u2026" : "\u4FDD\u5B58\u6280\u80FD"
                  }
                )
              ] })
            ]
          }
        ) : null,
        /* @__PURE__ */ jsx7(
          "div",
          {
            className: "dimo-draw-inset-group",
            style: {
              background: "var(--surface-card, var(--card))",
              border: "1px solid var(--border-subtle, var(--border))",
              borderRadius: "12px",
              overflow: "hidden"
            },
            children: visibleSkills.length === 0 ? /* @__PURE__ */ jsx7(
              "div",
              {
                style: {
                  padding: "32px 16px",
                  textAlign: "center",
                  fontSize: "12px",
                  color: "var(--text-muted, var(--muted-foreground))"
                },
                children: "\u5F53\u524D\u5206\u7C7B\u4E0B\u6682\u65E0\u79C1\u57DF\u7ED8\u56FE\u6280\u80FD"
              }
            ) : visibleSkills.map((rawSkill, index) => {
              const sk = rawSkill;
              const ruleBody = getSkillRuleBody(sk);
              const isInDraft = activeDraftSkillIds.includes(sk.id);
              const isConfirmDelete = confirmDeleteId === sk.id;
              return /* @__PURE__ */ jsxs7(
                "div",
                {
                  role: "button",
                  tabIndex: 0,
                  className: "dimo-draw-inset-row dimo-draw-skill-list-row",
                  onClick: () => setInspectSkillId(sk.id),
                  onKeyDown: (e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      setInspectSkillId(sk.id);
                    }
                  },
                  style: {
                    padding: "14px 16px",
                    display: "flex",
                    alignItems: "flex-start",
                    justifyContent: "space-between",
                    gap: "16px",
                    position: "relative",
                    cursor: "pointer",
                    borderTop: index > 0 ? "1px solid var(--border-subtle, rgba(128,128,128,0.12))" : "none"
                  },
                  children: [
                    /* @__PURE__ */ jsxs7("div", { style: { flex: 1, minWidth: 0 }, children: [
                      /* @__PURE__ */ jsxs7("div", { style: { display: "flex", alignItems: "center", gap: "8px", flexWrap: "wrap" }, children: [
                        /* @__PURE__ */ jsxs7(
                          "span",
                          {
                            style: {
                              display: "inline-flex",
                              alignItems: "center",
                              gap: "4px",
                              height: "22px",
                              padding: "0 7px",
                              borderRadius: "6px",
                              background: "var(--token-skill-bg, rgba(22,163,74,0.11))",
                              border: "1px solid var(--token-skill-border, rgba(22,163,74,0.24))",
                              color: "var(--token-skill-fg, #15803d)",
                              fontSize: "12px",
                              fontWeight: 500
                            },
                            children: [
                              /* @__PURE__ */ jsx7(
                                "svg",
                                {
                                  width: "11",
                                  height: "11",
                                  viewBox: "0 0 24 24",
                                  fill: "none",
                                  stroke: "currentColor",
                                  strokeWidth: "2",
                                  strokeLinecap: "round",
                                  strokeLinejoin: "round",
                                  children: /* @__PURE__ */ jsx7("path", { d: "m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z" })
                                }
                              ),
                              "$",
                              sk.name
                            ]
                          }
                        ),
                        /* @__PURE__ */ jsx7(
                          "span",
                          {
                            style: {
                              height: "20px",
                              padding: "0 7px",
                              borderRadius: "9999px",
                              background: "var(--surface-control, rgba(128,128,128,0.1))",
                              color: "var(--text-muted, var(--muted-foreground))",
                              fontSize: "10px",
                              fontWeight: 500,
                              display: "inline-flex",
                              alignItems: "center"
                            },
                            children: sk.category
                          }
                        ),
                        /* @__PURE__ */ jsx7(
                          "code",
                          {
                            style: {
                              fontSize: "10px",
                              color: "var(--text-subtle, var(--muted-foreground))",
                              fontFamily: "var(--font-mono, ui-monospace, monospace)"
                            },
                            children: sk.id
                          }
                        )
                      ] }),
                      /* @__PURE__ */ jsx7(
                        "div",
                        {
                          className: "dimo-draw-skill-rule-box",
                          style: {
                            marginTop: "8px",
                            padding: "8px 10px",
                            borderLeft: "2px solid var(--border-strong, var(--border))",
                            background: "var(--surface-frame, var(--muted, #f4f4f4))",
                            borderRadius: "0 6px 6px 0",
                            fontFamily: "var(--font-mono, ui-monospace, monospace)",
                            fontSize: "11px",
                            color: "var(--text-muted, var(--muted-foreground))",
                            lineHeight: 1.55,
                            whiteSpace: "pre-wrap",
                            wordBreak: "break-word"
                          },
                          children: ruleBody
                        }
                      )
                    ] }),
                    /* @__PURE__ */ jsxs7(
                      "div",
                      {
                        onClick: (e) => e.stopPropagation(),
                        style: {
                          display: "flex",
                          alignItems: "center",
                          gap: "6px",
                          flexShrink: 0
                        },
                        children: [
                          /* @__PURE__ */ jsx7(
                            "button",
                            {
                              type: "button",
                              onClick: () => setInspectSkillId(sk.id),
                              style: {
                                height: "28px",
                                padding: "0 9px",
                                borderRadius: "8px",
                                border: "none",
                                background: "transparent",
                                color: "var(--draw-text-muted, var(--muted-foreground))",
                                fontSize: "11px",
                                cursor: "pointer"
                              },
                              children: "\u67E5\u770B\u5185\u5BB9\u5305"
                            }
                          ),
                          /* @__PURE__ */ jsx7(
                            "button",
                            {
                              type: "button",
                              onClick: () => onInsertSkillToSession(sk),
                              style: {
                                height: "28px",
                                padding: "0 10px",
                                borderRadius: "8px",
                                border: isInDraft ? "1px solid var(--token-skill-border, rgba(22,163,74,0.35))" : "1px solid var(--border-subtle, var(--border))",
                                background: isInDraft ? "var(--token-skill-bg, rgba(22,163,74,0.11))" : "var(--surface-raised, var(--card))",
                                color: isInDraft ? "var(--token-skill-fg, #15803d)" : "var(--text-strong, var(--foreground))",
                                fontSize: "11px",
                                fontWeight: 500,
                                cursor: "pointer"
                              },
                              children: isInDraft ? "\u2713 \u5DF2\u63D2\u5165\u4F1A\u8BDD" : "+ \u63D2\u5165\u5230\u5F53\u524D\u4F1A\u8BDD"
                            }
                          ),
                          /* @__PURE__ */ jsx7(
                            "button",
                            {
                              type: "button",
                              onClick: () => openEdit(sk),
                              style: {
                                height: "28px",
                                padding: "0 9px",
                                borderRadius: "8px",
                                border: "none",
                                background: "transparent",
                                color: "var(--text-muted, var(--muted-foreground))",
                                fontSize: "11px",
                                cursor: "pointer"
                              },
                              children: "\u7F16\u8F91"
                            }
                          ),
                          isConfirmDelete ? /* @__PURE__ */ jsxs7(Fragment4, { children: [
                            /* @__PURE__ */ jsx7(
                              "button",
                              {
                                type: "button",
                                onClick: () => {
                                  setConfirmDeleteId(null);
                                  void onDeleteSkill(sk.id);
                                },
                                style: {
                                  height: "26px",
                                  padding: "0 8px",
                                  borderRadius: "6px",
                                  border: "none",
                                  background: "rgba(245, 24, 24, 0.14)",
                                  color: "var(--status-danger, #dc2626)",
                                  fontSize: "11px",
                                  fontWeight: 500,
                                  cursor: "pointer"
                                },
                                children: "\u786E\u8BA4"
                              }
                            ),
                            /* @__PURE__ */ jsx7(
                              "button",
                              {
                                type: "button",
                                onClick: () => setConfirmDeleteId(null),
                                style: {
                                  height: "26px",
                                  padding: "0 6px",
                                  borderRadius: "6px",
                                  border: "none",
                                  background: "transparent",
                                  color: "var(--text-muted, var(--muted-foreground))",
                                  fontSize: "11px",
                                  cursor: "pointer"
                                },
                                children: "\u53D6\u6D88"
                              }
                            )
                          ] }) : /* @__PURE__ */ jsx7(
                            "button",
                            {
                              type: "button",
                              onClick: () => setConfirmDeleteId(sk.id),
                              style: {
                                height: "28px",
                                padding: "0 8px",
                                borderRadius: "8px",
                                border: "none",
                                background: "transparent",
                                color: "var(--text-muted, var(--muted-foreground))",
                                fontSize: "11px",
                                cursor: "pointer"
                              },
                              children: "\u5220\u9664"
                            }
                          )
                        ]
                      }
                    )
                  ]
                },
                sk.id
              );
            })
          }
        )
      ]
    }
  );
}

// plugins/draw/src/components/StudioView.tsx
import React10, { useEffect as useEffect8, useMemo as useMemo7, useRef as useRef6, useState as useState11 } from "react";

// plugins/draw/src/components/AnnotationOverlay.tsx
import { useCallback as useCallback3, useEffect as useEffect5, useRef as useRef3, useState as useState8 } from "react";
import { jsx as jsx8, jsxs as jsxs8 } from "react/jsx-runtime";
var BRUSH_RATIO_BY_SIZE = {
  S: 0.018,
  M: 0.032,
  L: 0.055
};
function clamp01(value) {
  if (!Number.isFinite(value)) return 0;
  return Math.min(1, Math.max(0, value));
}
function round6(value) {
  return Math.round(value * 1e6) / 1e6;
}
function drawPinBadge(ctx, x, y, num, scale = 1) {
  const radius = 10 * scale;
  ctx.save();
  ctx.beginPath();
  ctx.arc(x, y, radius, 0, Math.PI * 2);
  ctx.fillStyle = "#f51818";
  ctx.fill();
  ctx.strokeStyle = "#ffffff";
  ctx.lineWidth = 1.8 * scale;
  ctx.stroke();
  ctx.fillStyle = "#ffffff";
  ctx.font = `600 ${Math.round(11 * scale)}px -apple-system, BlinkMacSystemFont, sans-serif`;
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.fillText(String(num), x, y + 0.5 * scale);
  ctx.restore();
}
function renderAnnotationGraphic(ctx, item, width, height, num, pinScale = 1) {
  ctx.save();
  if (item.kind === "rect" && item.rect) {
    const rx = item.rect.x * width;
    const ry = item.rect.y * height;
    const rw = item.rect.w * width;
    const rh = item.rect.h * height;
    ctx.fillStyle = "rgba(245, 24, 24, 0.14)";
    ctx.strokeStyle = "#f51818";
    ctx.lineWidth = Math.max(2, 2 * pinScale);
    ctx.fillRect(rx, ry, rw, rh);
    ctx.strokeRect(rx, ry, rw, rh);
    if (num !== null) drawPinBadge(ctx, rx, ry, num, pinScale);
  } else if (item.kind === "brush" && item.brushPath && item.brushPath.length > 0) {
    const brushPx = Math.max(6, (item.brushRadius ?? BRUSH_RATIO_BY_SIZE.M) * width * 2);
    ctx.strokeStyle = "rgba(242, 174, 73, 0.56)";
    ctx.lineWidth = brushPx;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    ctx.beginPath();
    ctx.moveTo(item.brushPath[0][0] * width, item.brushPath[0][1] * height);
    for (let i = 1; i < item.brushPath.length; i += 1) {
      ctx.lineTo(item.brushPath[i][0] * width, item.brushPath[i][1] * height);
    }
    if (item.brushPath.length === 1) {
      ctx.lineTo(item.brushPath[0][0] * width + 0.5, item.brushPath[0][1] * height + 0.5);
    }
    ctx.stroke();
    if (num !== null) {
      drawPinBadge(
        ctx,
        item.brushPath[0][0] * width,
        item.brushPath[0][1] * height,
        num,
        pinScale
      );
    }
  } else if (item.kind === "pin" && item.point && num !== null) {
    drawPinBadge(ctx, item.point.x * width, item.point.y * height, num, pinScale);
  }
  ctx.restore();
}
function hydrateInitial(initial) {
  if (!initial || initial.length === 0) return [];
  return initial.map((ann, idx) => ({
    id: `ann_init_${idx}_${ann.index}`,
    kind: ann.kind,
    rect: ann.rect ? { ...ann.rect } : void 0,
    brushPath: ann.brushPath ? ann.brushPath.map((p) => [p[0], p[1]]) : void 0,
    brushRadius: ann.brushRadius,
    point: ann.point ? { ...ann.point } : void 0,
    note: ann.note || ""
  }));
}
function AnnotationOverlay({
  image,
  imageUrl,
  initialAnnotations,
  onClose,
  onSendAnnotations
}) {
  const [tool, setTool] = useState8("rect");
  const [brushSize, setBrushSize] = useState8("M");
  const [items, setItems] = useState8(() => hydrateInitial(initialAnnotations));
  const [canvasDims, setCanvasDims] = useState8({
    w: image.width > 0 ? image.width : 960,
    h: image.height > 0 ? image.height : 600
  });
  const canvasRef = useRef3(null);
  const imgRef = useRef3(null);
  const drawingRef = useRef3({
    active: false,
    start: [0, 0],
    brushPts: [],
    preview: null
  });
  const redraw = useCallback3(
    (preview = null) => {
      const cv = canvasRef.current;
      if (!cv) return;
      const ctx = cv.getContext("2d");
      if (!ctx) return;
      ctx.clearRect(0, 0, cv.width, cv.height);
      const scale = Math.max(1, cv.width / 640);
      items.forEach((item, idx) => {
        renderAnnotationGraphic(ctx, item, cv.width, cv.height, idx + 1, scale);
      });
      if (preview) {
        renderAnnotationGraphic(ctx, preview, cv.width, cv.height, null, scale);
      }
    },
    [items]
  );
  useEffect5(() => {
    redraw(drawingRef.current.preview);
  }, [redraw, canvasDims]);
  const toNormalized = (e) => {
    const cv = canvasRef.current;
    if (!cv) return [0, 0];
    const rect = cv.getBoundingClientRect();
    const nx = rect.width > 0 ? (e.clientX - rect.left) / rect.width : 0;
    const ny = rect.height > 0 ? (e.clientY - rect.top) / rect.height : 0;
    return [clamp01(nx), clamp01(ny)];
  };
  const handlePointerDown = (e) => {
    if (e.button !== 0) return;
    const pt = toNormalized(e);
    if (tool === "pin") {
      setItems((prev) => [
        ...prev,
        {
          id: `ann_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
          kind: "pin",
          point: { x: round6(pt[0]), y: round6(pt[1]) },
          note: ""
        }
      ]);
      return;
    }
    drawingRef.current = {
      active: true,
      start: pt,
      brushPts: [pt],
      preview: tool === "brush" ? { kind: "brush", brushPath: [pt], brushRadius: BRUSH_RATIO_BY_SIZE[brushSize] } : null
    };
    e.currentTarget.setPointerCapture(e.pointerId);
    redraw(drawingRef.current.preview);
  };
  const handlePointerMove = (e) => {
    if (!drawingRef.current.active) return;
    const pt = toNormalized(e);
    if (tool === "rect") {
      const [sx, sy] = drawingRef.current.start;
      const preview = {
        kind: "rect",
        rect: {
          x: Math.min(sx, pt[0]),
          y: Math.min(sy, pt[1]),
          w: Math.abs(pt[0] - sx),
          h: Math.abs(pt[1] - sy)
        }
      };
      drawingRef.current.preview = preview;
      redraw(preview);
    } else if (tool === "brush") {
      drawingRef.current.brushPts.push(pt);
      const preview = {
        kind: "brush",
        brushPath: drawingRef.current.brushPts,
        brushRadius: BRUSH_RATIO_BY_SIZE[brushSize]
      };
      drawingRef.current.preview = preview;
      redraw(preview);
    }
  };
  const handlePointerUp = (e) => {
    if (!drawingRef.current.active) return;
    drawingRef.current.active = false;
    const pt = toNormalized(e);
    const id = `ann_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
    if (tool === "rect") {
      const [sx, sy] = drawingRef.current.start;
      const x = clamp01(Math.min(sx, pt[0]));
      const y = clamp01(Math.min(sy, pt[1]));
      const w = clamp01(Math.min(1 - x, Math.abs(pt[0] - sx)));
      const h = clamp01(Math.min(1 - y, Math.abs(pt[1] - sy)));
      if (w >= 0.015 && h >= 0.015) {
        setItems((prev) => [
          ...prev,
          {
            id,
            kind: "rect",
            rect: { x: round6(x), y: round6(y), w: round6(w), h: round6(h) },
            note: ""
          }
        ]);
      }
    } else if (tool === "brush") {
      const pts = drawingRef.current.brushPts.map(
        ([px, py]) => [round6(clamp01(px)), round6(clamp01(py))]
      );
      if (pts.length > 0) {
        setItems((prev) => [
          ...prev,
          {
            id,
            kind: "brush",
            brushPath: pts,
            brushRadius: BRUSH_RATIO_BY_SIZE[brushSize],
            note: ""
          }
        ]);
      }
    }
    drawingRef.current.preview = null;
    redraw(null);
  };
  const handleUndo = () => {
    setItems((prev) => prev.slice(0, -1));
  };
  const handleClear = () => {
    setItems([]);
  };
  const handleNoteChange = (id, note) => {
    setItems((prev) => prev.map((it) => it.id === id ? { ...it, note } : it));
  };
  const handleRemoveItem = (id) => {
    setItems((prev) => prev.filter((it) => it.id !== id));
  };
  const handleSend = () => {
    if (items.length === 0) return;
    const imgEl = imgRef.current;
    const natW = imgEl?.naturalWidth || canvasDims.w || 1024;
    const natH = imgEl?.naturalHeight || canvasDims.h || 640;
    const maxEdge = 1536;
    const ratio = Math.min(1, maxEdge / Math.max(natW, natH));
    const outW = Math.max(64, Math.round(natW * ratio));
    const outH = Math.max(64, Math.round(natH * ratio));
    const normalized = items.map((item, idx) => {
      const defaultNote = item.kind === "brush" ? "\u6D82\u62B9\u533A\u57DF\u5C40\u90E8\u91CD\u7ED8" : item.kind === "pin" ? "\u8C03\u6574\u6807\u8BB0\u70B9\u5C40\u90E8\u7EC6\u8282" : "\u6846\u9009\u533A\u57DF\u5C40\u90E8\u7CBE\u4FEE";
      const base = {
        index: idx + 1,
        kind: item.kind,
        note: item.note.trim() || defaultNote
      };
      if (item.kind === "rect" && item.rect) {
        base.rect = {
          x: round6(clamp01(item.rect.x)),
          y: round6(clamp01(item.rect.y)),
          w: round6(Math.max(1e-3, Math.min(1 - item.rect.x, item.rect.w))),
          h: round6(Math.max(1e-3, Math.min(1 - item.rect.y, item.rect.h)))
        };
      } else if (item.kind === "brush" && item.brushPath) {
        base.brushPath = item.brushPath;
        base.brushRadius = item.brushRadius ?? BRUSH_RATIO_BY_SIZE.M;
      } else if (item.kind === "pin" && item.point) {
        base.point = item.point;
      }
      return base;
    });
    const maskCanvas = document.createElement("canvas");
    maskCanvas.width = outW;
    maskCanvas.height = outH;
    const maskCtx = maskCanvas.getContext("2d");
    if (maskCtx) {
      maskCtx.fillStyle = "#000000";
      maskCtx.fillRect(0, 0, outW, outH);
      maskCtx.fillStyle = "#ffffff";
      maskCtx.strokeStyle = "#ffffff";
      maskCtx.lineCap = "round";
      maskCtx.lineJoin = "round";
      for (const ann of normalized) {
        if (ann.kind === "rect" && ann.rect) {
          maskCtx.fillRect(
            ann.rect.x * outW,
            ann.rect.y * outH,
            ann.rect.w * outW,
            ann.rect.h * outH
          );
        } else if (ann.kind === "brush" && ann.brushPath && ann.brushPath.length > 0) {
          maskCtx.lineWidth = Math.max(8, (ann.brushRadius ?? BRUSH_RATIO_BY_SIZE.M) * outW * 2);
          maskCtx.beginPath();
          maskCtx.moveTo(ann.brushPath[0][0] * outW, ann.brushPath[0][1] * outH);
          for (let i = 1; i < ann.brushPath.length; i += 1) {
            maskCtx.lineTo(ann.brushPath[i][0] * outW, ann.brushPath[i][1] * outH);
          }
          if (ann.brushPath.length === 1) {
            maskCtx.lineTo(ann.brushPath[0][0] * outW + 0.5, ann.brushPath[0][1] * outH + 0.5);
          }
          maskCtx.stroke();
        } else if (ann.kind === "pin" && ann.point) {
          const pinMaskRadius = Math.max(20, Math.round(outW * 0.04));
          maskCtx.beginPath();
          maskCtx.arc(ann.point.x * outW, ann.point.y * outH, pinMaskRadius, 0, Math.PI * 2);
          maskCtx.fill();
        }
      }
    }
    const maskDataUrl = maskCanvas.toDataURL("image/png");
    const previewCanvas = document.createElement("canvas");
    previewCanvas.width = outW;
    previewCanvas.height = outH;
    const previewCtx = previewCanvas.getContext("2d");
    if (previewCtx) {
      previewCtx.fillStyle = "#111111";
      previewCtx.fillRect(0, 0, outW, outH);
      if (imgEl && imgEl.complete && imgEl.naturalWidth > 0) {
        try {
          previewCtx.drawImage(imgEl, 0, 0, outW, outH);
        } catch {
        }
      }
      const pinScale = Math.max(1, outW / 560);
      normalized.forEach((ann) => {
        renderAnnotationGraphic(previewCtx, ann, outW, outH, ann.index, pinScale);
      });
    }
    let annotatedPreviewDataUrl = "";
    try {
      annotatedPreviewDataUrl = previewCanvas.toDataURL("image/png");
    } catch {
      annotatedPreviewDataUrl = imageUrl;
    }
    onSendAnnotations({
      sourceImageId: image.id,
      sourceTitle: image.title,
      maskDataUrl,
      annotatedPreviewDataUrl,
      annotations: normalized
    });
  };
  return /* @__PURE__ */ jsxs8(
    "div",
    {
      className: "dimo-draw-anno-overlay",
      role: "dialog",
      "aria-label": `\u6807\u6CE8\u4FEE\u6539 ${image.title}`,
      onPointerDown: (e) => e.stopPropagation(),
      onWheel: (e) => e.stopPropagation(),
      children: [
        /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-anno-topbar", children: [
          /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-toolbar-group", style: { minWidth: 0 }, children: [
            /* @__PURE__ */ jsx8(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                onClick: onClose,
                children: "\u2190 \u8FD4\u56DE\u753B\u5E03"
              }
            ),
            /* @__PURE__ */ jsxs8(
              "span",
              {
                style: {
                  fontSize: 12,
                  fontWeight: 600,
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis"
                },
                children: [
                  "\u6807\u6CE8\u4FEE\u6539 \xB7 ",
                  image.title
                ]
              }
            )
          ] }),
          /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-toolbar-group", children: [
            /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-seg-control", role: "tablist", "aria-label": "\u6807\u6CE8\u5DE5\u5177", children: [
              /* @__PURE__ */ jsx8(
                "button",
                {
                  type: "button",
                  className: `dimo-draw-seg-item ${tool === "rect" ? "active" : ""}`,
                  onClick: () => setTool("rect"),
                  children: "\u753B\u6846"
                }
              ),
              /* @__PURE__ */ jsx8(
                "button",
                {
                  type: "button",
                  className: `dimo-draw-seg-item ${tool === "brush" ? "active" : ""}`,
                  onClick: () => setTool("brush"),
                  children: "\u6D82\u62B9\u8499\u7248"
                }
              ),
              /* @__PURE__ */ jsx8(
                "button",
                {
                  type: "button",
                  className: `dimo-draw-seg-item ${tool === "pin" ? "active" : ""}`,
                  onClick: () => setTool("pin"),
                  children: "\u70B9\u9009\u6807\u8BB0"
                }
              )
            ] }),
            tool === "brush" ? /* @__PURE__ */ jsx8("div", { className: "dimo-draw-seg-control", "aria-label": "\u7B14\u5237\u7C97\u7EC6", children: ["S", "M", "L"].map((sz) => /* @__PURE__ */ jsx8(
              "button",
              {
                type: "button",
                className: `dimo-draw-seg-item ${brushSize === sz ? "active" : ""}`,
                onClick: () => setBrushSize(sz),
                children: sz
              },
              sz
            )) }) : null
          ] }),
          /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-toolbar-group", children: [
            /* @__PURE__ */ jsx8(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                disabled: items.length === 0,
                onClick: handleUndo,
                children: "\u64A4\u9500"
              }
            ),
            /* @__PURE__ */ jsx8(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                disabled: items.length === 0,
                onClick: handleClear,
                children: "\u6E05\u7A7A"
              }
            ),
            /* @__PURE__ */ jsxs8(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                disabled: items.length === 0,
                onClick: handleSend,
                children: [
                  "\u4E00\u952E\u53D1\u9001\u5230\u4F1A\u8BDD",
                  /* @__PURE__ */ jsx8(SendIcon, { size: 12 })
                ]
              }
            )
          ] })
        ] }),
        /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-anno-workspace", children: [
          /* @__PURE__ */ jsx8("div", { className: "dimo-draw-anno-stage-wrap", children: /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-anno-stage", children: [
            /* @__PURE__ */ jsx8(
              "img",
              {
                ref: imgRef,
                src: imageUrl,
                alt: image.title,
                crossOrigin: "anonymous",
                onLoad: (e) => {
                  const el = e.currentTarget;
                  if (el.naturalWidth > 0 && el.naturalHeight > 0) {
                    setCanvasDims({ w: el.naturalWidth, h: el.naturalHeight });
                  }
                }
              }
            ),
            /* @__PURE__ */ jsx8(
              "canvas",
              {
                ref: canvasRef,
                className: "dimo-draw-anno-canvas",
                width: canvasDims.w,
                height: canvasDims.h,
                onPointerDown: handlePointerDown,
                onPointerMove: handlePointerMove,
                onPointerUp: handlePointerUp,
                onPointerCancel: handlePointerUp
              }
            )
          ] }) }),
          /* @__PURE__ */ jsxs8("aside", { className: "dimo-draw-anno-side", children: [
            /* @__PURE__ */ jsxs8("div", { style: { display: "flex", justifyContent: "space-between", alignItems: "center" }, children: [
              /* @__PURE__ */ jsx8("span", { style: { fontSize: 12, fontWeight: 600 }, children: "\u6587\u5B57\u6279\u6CE8\u5217\u8868" }),
              /* @__PURE__ */ jsxs8("span", { className: "dimo-draw-badge dimo-draw-tnum", children: [
                items.length,
                " \u5904"
              ] })
            ] }),
            /* @__PURE__ */ jsx8("div", { style: { fontSize: 11, color: "var(--draw-text-muted)" }, children: "\u5728\u5DE6\u4FA7\u753B\u9762\u62D6\u62FD\u753B\u6846\u3001\u6D82\u62B9\u6216\u70B9\u9009\uFF0C\u6BCF\u5904\u81EA\u52A8\u7F16\u53F7\u5E76\u586B\u5199\u4FEE\u6539\u610F\u89C1\u3002" }),
            /* @__PURE__ */ jsx8("div", { className: "dimo-draw-anno-list", children: items.length > 0 ? items.map((item, idx) => /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-anno-card", children: [
              /* @__PURE__ */ jsxs8("div", { className: "dimo-draw-anno-card-head", children: [
                /* @__PURE__ */ jsxs8("span", { style: { display: "inline-flex", alignItems: "center", gap: 5 }, children: [
                  /* @__PURE__ */ jsx8("span", { className: "dimo-draw-anno-num", children: idx + 1 }),
                  /* @__PURE__ */ jsx8("span", { children: item.kind === "rect" ? "\u753B\u6846\u533A\u57DF" : item.kind === "brush" ? "\u6D82\u62B9\u8499\u7248" : "\u70B9\u9009\u4F4D\u7F6E" })
                ] }),
                /* @__PURE__ */ jsx8(
                  "button",
                  {
                    type: "button",
                    className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
                    "aria-label": `\u5220\u9664\u6807\u6CE8 #${idx + 1}`,
                    onClick: () => handleRemoveItem(item.id),
                    children: /* @__PURE__ */ jsx8(TrashIcon, { size: 12 })
                  }
                )
              ] }),
              /* @__PURE__ */ jsx8(
                "input",
                {
                  type: "text",
                  className: "dimo-draw-anno-input",
                  value: item.note,
                  placeholder: "\u8F93\u5165\u6B64\u533A\u57DF\u7684\u4FEE\u6539\u6279\u6CE8\u2026",
                  onChange: (e) => handleNoteChange(item.id, e.target.value)
                }
              )
            ] }, item.id)) : /* @__PURE__ */ jsx8(
              "div",
              {
                style: {
                  fontSize: 12,
                  color: "var(--draw-text-subtle)",
                  textAlign: "center",
                  padding: "24px 8px"
                },
                children: "\u5728\u5DE6\u4FA7\u753B\u9762\u62D6\u62FD\u753B\u6846\u3001\u6D82\u62B9\u8499\u7248\u6216\u70B9\u9009\u6807\u8BB0\u6DFB\u52A0\u6279\u6CE8"
              }
            ) }),
            /* @__PURE__ */ jsx8(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-primary",
                style: { width: "100%" },
                disabled: items.length === 0,
                onClick: handleSend,
                children: "\u4E00\u952E\u53D1\u9001\u5230\u4F1A\u8BDD\u4FEE\u6539"
              }
            )
          ] })
        ] })
      ]
    }
  );
}

// plugins/draw/src/components/ComposerPanel.tsx
import { useCallback as useCallback4, useEffect as useEffect6, useMemo as useMemo5, useRef as useRef4, useState as useState9 } from "react";
import { jsx as jsx9, jsxs as jsxs9 } from "react/jsx-runtime";
var RATIO_OPTIONS = ["1:1", "16:9", "4:3", "3:4", "9:16", "3:2", "2:3", "21:9"];
var RESOLUTION_OPTIONS = ["1K", "2K", "4K"];
var COUNT_OPTIONS = [1, 2, 4, 8];
var INLINE_SKILL_TOKEN_REGEX = /(\$[\p{L}_][\p{L}\p{N}_-]*)/gu;
var DOLLAR_TRIGGER_REGEX = /(?:^|[\s\u00A0])\$([\p{L}\p{N}_-]*)$/u;
function readFileAsDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : "");
    reader.onerror = () => reject(reader.error ?? new Error("\u8BFB\u53D6\u56FE\u7247\u5931\u8D25"));
    reader.readAsDataURL(file);
  });
}
function findSelectedModel(profiles, profileId, modelId) {
  const enabledProfiles = profiles.filter((p) => p.enabled !== false);
  const directProfile = enabledProfiles.find((p) => p.id === profileId) ?? null;
  if (directProfile) {
    const enabledModels = directProfile.models.filter((m) => m.enabled !== false);
    const pool = enabledModels.length > 0 ? enabledModels : directProfile.models;
    const directModel = pool.find((m) => m.id === modelId) ?? pool[0] ?? null;
    if (directModel) return { profile: directProfile, model: directModel };
  }
  for (const p of enabledProfiles) {
    const firstModel = p.models.find((m) => m.enabled !== false) ?? p.models[0];
    if (firstModel) return { profile: p, model: firstModel };
  }
  return { profile: null, model: null };
}
function createSkillTokenNode(tokenText) {
  const normalized = tokenText.startsWith("$") ? tokenText : `$${tokenText}`;
  const span = document.createElement("span");
  span.className = "dimo-draw-skill-token dimo-draw-skill-token--inline";
  span.contentEditable = "false";
  span.setAttribute("data-skill-token", normalized);
  const svgNS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(svgNS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "11");
  svg.setAttribute("height", "11");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.85");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("class", "dimo-draw-ic");
  svg.setAttribute("aria-hidden", "true");
  const p1 = document.createElementNS(svgNS, "path");
  p1.setAttribute("d", "m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z");
  svg.appendChild(p1);
  const label = document.createElement("span");
  label.textContent = normalized;
  span.appendChild(svg);
  span.appendChild(label);
  return span;
}
function serializeEditorNode(node) {
  if (node.nodeType === Node.TEXT_NODE) {
    return (node.textContent ?? "").replace(/\u00A0/g, " ");
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return "";
  const el = node;
  const token = el.getAttribute("data-skill-token");
  if (token) return token;
  if (el.tagName === "BR") return "\n";
  let out = "";
  for (let i = 0; i < el.childNodes.length; i += 1) {
    const child = el.childNodes[i];
    if (child.nodeType === Node.ELEMENT_NODE && (child.tagName === "DIV" || child.tagName === "P")) {
      if (out.length > 0 && !out.endsWith("\n")) out += "\n";
      out += serializeEditorNode(child);
    } else {
      out += serializeEditorNode(child);
    }
  }
  return out;
}
function serializeEditorRoot(root) {
  const raw = serializeEditorNode(root);
  if (raw === "\n") return "";
  return raw;
}
function renderTextToEditorDom(root, value) {
  root.innerHTML = "";
  if (!value) return;
  const lines = value.split("\n");
  lines.forEach((line, lineIdx) => {
    if (lineIdx > 0) root.appendChild(document.createElement("br"));
    if (!line) return;
    const parts = line.split(INLINE_SKILL_TOKEN_REGEX);
    for (const part of parts) {
      if (!part) continue;
      if (part.startsWith("$") && part.length > 1) {
        root.appendChild(createSkillTokenNode(part));
      } else {
        root.appendChild(document.createTextNode(part));
      }
    }
  });
}
function placeCaretAfterNode(node) {
  const sel = window.getSelection();
  if (!sel) return null;
  const range = document.createRange();
  range.setStartAfter(node);
  range.collapse(true);
  sel.removeAllRanges();
  sel.addRange(range);
  return range.cloneRange();
}
function placeCaretAtEnd(root) {
  const sel = window.getSelection();
  if (!sel) return null;
  const range = document.createRange();
  range.selectNodeContents(root);
  range.collapse(false);
  sel.removeAllRanges();
  sel.addRange(range);
  return range.cloneRange();
}
function ComposerPanel({
  text,
  params,
  providerProfiles,
  skills,
  assets,
  pendingAttachments,
  isGenerating = false,
  resolveImageUrl,
  onTextChange,
  onParamsChange,
  onAddAttachment,
  onRemoveAttachment,
  onClearAttachments,
  onSend,
  onNavigateSkills,
  onOpenSettings
}) {
  const [openPopover, setOpenPopover] = useState9(null);
  const [activeParamSection, setActiveParamSection] = useState9(null);
  const [skillQuery, setSkillQuery] = useState9("");
  const [skillTriggerMode, setSkillTriggerMode] = useState9("button");
  const [activeSkillIdx, setActiveSkillIdx] = useState9(0);
  const [batchOpen, setBatchOpen] = useState9(false);
  const [batchText, setBatchText] = useState9("");
  const [dragOver, setDragOver] = useState9(false);
  const [drawerCollapsed, setDrawerCollapsed] = useState9(false);
  const stackRef = useRef4(null);
  const editorRef = useRef4(null);
  const fileInputRef = useRef4(null);
  const savedRangeRef = useRef4(null);
  const lastEmittedTextRef = useRef4(text);
  const enabledGroups = useMemo5(
    () => providerProfiles.filter((p) => p.enabled).map((p) => ({
      profile: p,
      models: p.models.filter((m) => m.enabled)
    })).filter((g) => g.models.length > 0),
    [providerProfiles]
  );
  const { profile: activeProfile, model: activeModel } = useMemo5(
    () => findSelectedModel(providerProfiles, params.profileId, params.modelId),
    [providerProfiles, params.profileId, params.modelId]
  );
  const capabilities = activeModel?.capabilities ?? null;
  const batchLines = useMemo5(
    () => batchText.split(/\r?\n/).map((line) => line.trim()).filter(Boolean),
    [batchText]
  );
  const filteredSkills = useMemo5(() => {
    const q = skillQuery.trim().toLowerCase();
    if (!q) return skills;
    return skills.filter(
      (sk) => sk.name.toLowerCase().includes(q) || sk.category.toLowerCase().includes(q) || (sk.summary || "").toLowerCase().includes(q)
    );
  }, [skills, skillQuery]);
  useEffect6(() => {
    if (pendingAttachments.length === 0 && drawerCollapsed) {
      setDrawerCollapsed(false);
    }
  }, [pendingAttachments.length, drawerCollapsed]);
  useEffect6(() => {
    setActiveSkillIdx((idx) => filteredSkills.length === 0 ? 0 : Math.min(idx, filteredSkills.length - 1));
  }, [filteredSkills.length]);
  useEffect6(() => {
    const editor = editorRef.current;
    if (!editor) return;
    if (text === lastEmittedTextRef.current) return;
    lastEmittedTextRef.current = text;
    renderTextToEditorDom(editor, text);
    if (document.activeElement === editor) {
      savedRangeRef.current = placeCaretAtEnd(editor);
    } else {
      savedRangeRef.current = null;
    }
  }, [text]);
  useEffect6(() => {
    const editor = editorRef.current;
    if (!editor) return;
    if (text) {
      renderTextToEditorDom(editor, text);
    }
  }, []);
  useEffect6(() => {
    if (!openPopover) return;
    const handlePointerDown = (e) => {
      if (stackRef.current && !stackRef.current.contains(e.target)) {
        setOpenPopover(null);
        setActiveParamSection(null);
      }
    };
    const handleKeyDown = (e) => {
      if (e.key === "Escape") {
        setOpenPopover(null);
        setActiveParamSection(null);
      }
    };
    document.addEventListener("mousedown", handlePointerDown);
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("mousedown", handlePointerDown);
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [openPopover]);
  const captureCaretRange = useCallback4(() => {
    const editor = editorRef.current;
    const sel = window.getSelection();
    if (!editor || !sel || sel.rangeCount === 0) return;
    const range = sel.getRangeAt(0);
    if (editor.contains(range.startContainer) && editor.contains(range.endContainer)) {
      savedRangeRef.current = range.cloneRange();
    }
  }, []);
  const detectDollarTrigger = useCallback4(() => {
    const editor = editorRef.current;
    const sel = window.getSelection();
    if (!editor || !sel || sel.rangeCount === 0 || !sel.isCollapsed) return;
    const range = sel.getRangeAt(0);
    if (!editor.contains(range.startContainer)) return;
    if (range.startContainer.nodeType === Node.TEXT_NODE) {
      const beforeCaret = (range.startContainer.textContent ?? "").slice(0, range.startOffset);
      const match = beforeCaret.match(DOLLAR_TRIGGER_REGEX);
      if (match) {
        setSkillTriggerMode("dollar");
        setSkillQuery(match[1] ?? "");
        setActiveSkillIdx(0);
        setOpenPopover("skills");
        return;
      }
    }
    if (openPopover === "skills" && skillTriggerMode === "dollar") {
      setOpenPopover(null);
      setSkillQuery("");
    }
  }, [openPopover, skillTriggerMode]);
  const emitEditorText = useCallback4(() => {
    const editor = editorRef.current;
    if (!editor) return;
    const serialized = serializeEditorRoot(editor);
    lastEmittedTextRef.current = serialized;
    onTextChange(serialized);
  }, [onTextChange]);
  const insertSkillAtCaret = useCallback4(
    (skill) => {
      const editor = editorRef.current;
      if (!editor) return;
      editor.focus();
      const sel = window.getSelection();
      let range = null;
      if (sel && sel.rangeCount > 0) {
        const current = sel.getRangeAt(0);
        if (editor.contains(current.startContainer) && editor.contains(current.endContainer)) {
          range = current.cloneRange();
        }
      }
      if (!range && savedRangeRef.current && editor.contains(savedRangeRef.current.startContainer) && editor.contains(savedRangeRef.current.endContainer)) {
        range = savedRangeRef.current.cloneRange();
      }
      if (!range) {
        range = document.createRange();
        range.selectNodeContents(editor);
        range.collapse(false);
      }
      if (skillTriggerMode === "dollar" && range.collapsed && range.startContainer.nodeType === Node.TEXT_NODE) {
        const textNode = range.startContainer;
        const before = (textNode.textContent ?? "").slice(0, range.startOffset);
        const match = before.match(DOLLAR_TRIGGER_REGEX);
        if (match) {
          const fullMatchedLen = match[1].length + 1;
          range.setStart(textNode, Math.max(0, range.startOffset - fullMatchedLen));
        }
      }
      range.deleteContents();
      let needsLeadingSpace = false;
      if (range.startContainer.nodeType === Node.TEXT_NODE && range.startOffset > 0) {
        const prevChar = (range.startContainer.textContent ?? "")[range.startOffset - 1];
        if (prevChar && !/\s/.test(prevChar)) needsLeadingSpace = true;
      }
      const tokenEl = createSkillTokenNode(`$${skill.name}`);
      const trailingSpace = document.createTextNode("\xA0");
      const frag = document.createDocumentFragment();
      if (needsLeadingSpace) frag.appendChild(document.createTextNode(" "));
      frag.appendChild(tokenEl);
      frag.appendChild(trailingSpace);
      range.insertNode(frag);
      savedRangeRef.current = placeCaretAfterNode(trailingSpace);
      setOpenPopover(null);
      setSkillQuery("");
      setSkillTriggerMode("button");
      emitEditorText();
    },
    [emitEditorText, skillTriggerMode]
  );
  const togglePopover = (kind) => {
    setOpenPopover((prev) => {
      const next = prev === kind ? null : kind;
      if (next !== "params") setActiveParamSection(null);
      if (next === "skills") {
        setSkillTriggerMode("button");
        setSkillQuery("");
        setActiveSkillIdx(0);
      }
      return next;
    });
  };
  const attachImageFiles = async (files) => {
    const list = Array.from(files).filter((f) => f.type.startsWith("image/"));
    for (const file of list) {
      try {
        const dataUrl = await readFileAsDataUrl(file);
        if (!dataUrl) continue;
        onAddAttachment({
          id: `up_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 7)}`,
          kind: "upload",
          label: file.name || "\u7C98\u8D34\u56FE\u7247.png",
          previewUrl: dataUrl,
          dataUrl,
          mimeType: file.type || "image/png"
        });
      } catch {
      }
    }
  };
  const handlePaste = (e) => {
    const items = e.clipboardData?.items;
    if (items) {
      const imageFiles = [];
      for (let i = 0; i < items.length; i += 1) {
        const item = items[i];
        if (item.kind === "file" && item.type.startsWith("image/")) {
          const f = item.getAsFile();
          if (f) imageFiles.push(f);
        }
      }
      if (imageFiles.length > 0) {
        e.preventDefault();
        void attachImageFiles(imageFiles);
        return;
      }
    }
    const plain = e.clipboardData?.getData("text/plain");
    if (typeof plain === "string") {
      e.preventDefault();
      document.execCommand("insertText", false, plain);
      captureCaretRange();
      emitEditorText();
    }
  };
  const handleDrop = (e) => {
    e.preventDefault();
    setDragOver(false);
    if (e.dataTransfer?.files?.length) {
      void attachImageFiles(e.dataTransfer.files);
    }
  };
  const handleModelSelect = (combined) => {
    const sep = combined.indexOf("::");
    if (sep === -1) return;
    const nextProfileId = combined.slice(0, sep);
    const nextModelId = combined.slice(sep + 2);
    const { model } = findSelectedModel(providerProfiles, nextProfileId, nextModelId);
    const patch = {
      profileId: nextProfileId,
      modelId: nextModelId
    };
    if (model?.capabilities) {
      const caps = model.capabilities;
      if (caps.supportedRatios.length > 0 && !caps.supportedRatios.includes(params.ratio)) {
        patch.ratio = caps.supportedRatios[0];
      }
      if (caps.supportedResolutions.length > 0 && !caps.supportedResolutions.includes(params.resolution)) {
        patch.resolution = caps.supportedResolutions[0];
      }
      if (!caps.transparentBg && params.transparentBg) {
        patch.transparentBg = false;
      }
      if (!caps.supportsSeed && params.lockSeed) {
        patch.lockSeed = false;
        patch.seed = null;
      }
    }
    onParamsChange(patch);
  };
  const handleSubmit = () => {
    if (isGenerating) return;
    const currentText = editorRef.current ? serializeEditorRoot(editorRef.current) : text;
    const trimmed = currentText.trim();
    const lines = batchOpen ? batchLines : void 0;
    if (!trimmed && pendingAttachments.length === 0 && (!lines || lines.length === 0)) {
      return;
    }
    setOpenPopover(null);
    setActiveParamSection(null);
    onSend({
      text: trimmed,
      batchLines: lines && lines.length > 0 ? lines : void 0
    });
    if (batchOpen && lines && lines.length > 0) {
      setBatchOpen(false);
    }
  };
  const handleEditorKeyDown = (e) => {
    if (openPopover === "skills" && filteredSkills.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setActiveSkillIdx((idx) => (idx + 1) % filteredSkills.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setActiveSkillIdx((idx) => (idx - 1 + filteredSkills.length) % filteredSkills.length);
        return;
      }
      if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey && !e.nativeEvent.isComposing) {
        e.preventDefault();
        const chosen = filteredSkills[activeSkillIdx] ?? filteredSkills[0];
        if (chosen) insertSkillAtCaret(chosen);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setOpenPopover(null);
        return;
      }
    }
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      handleSubmit();
    }
  };
  const canSend = !isGenerating && (text.trim().length > 0 || pendingAttachments.length > 0 || batchOpen && batchLines.length > 0);
  const lockSeedOn = Boolean(params.lockSeed || params.seed !== null && params.seed !== void 0);
  const seedSupported = capabilities ? capabilities.supportsSeed : true;
  const transparentSupported = capabilities ? capabilities.transparentBg : true;
  const editSupported = capabilities ? capabilities.imageEdit || capabilities.maskInpaint : true;
  const refUnsupported = pendingAttachments.length > 0 && capabilities !== null && capabilities.maxReferenceImages === 0;
  return /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-composer-stack", ref: stackRef, children: [
    /* @__PURE__ */ jsx9(
      "input",
      {
        ref: fileInputRef,
        type: "file",
        accept: "image/*",
        multiple: true,
        style: { display: "none" },
        onChange: (e) => {
          if (e.target.files?.length) {
            void attachImageFiles(e.target.files);
            e.target.value = "";
          }
          setOpenPopover(null);
        }
      }
    ),
    openPopover === "skills" ? /* @__PURE__ */ jsx9(
      "div",
      {
        className: "dimo-draw-command-menu",
        role: "listbox",
        "aria-label": "\u63D2\u5165\u7ED8\u56FE\u6280\u80FD Token",
        onMouseDown: (e) => {
          if (e.target.tagName !== "INPUT") {
            e.preventDefault();
          }
        },
        children: filteredSkills.length > 0 ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-command-list", children: filteredSkills.map((sk, idx) => {
          const isActive = idx === activeSkillIdx;
          const desc = sk.summary || sk.category;
          return /* @__PURE__ */ jsxs9(
            "button",
            {
              type: "button",
              role: "option",
              "aria-selected": isActive,
              className: `dimo-draw-command-row ${isActive ? "active" : ""}`,
              onMouseEnter: () => setActiveSkillIdx(idx),
              onClick: () => insertSkillAtCaret(sk),
              children: [
                /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-command-name", children: [
                  "$",
                  sk.name
                ] }),
                desc ? /* @__PURE__ */ jsx9("span", { className: "dimo-draw-command-desc", title: desc, children: desc }) : null
              ]
            },
            sk.id
          );
        }) }) : /* @__PURE__ */ jsx9("div", { className: "dimo-draw-command-empty", children: skills.length === 0 ? /* @__PURE__ */ jsx9(
          "button",
          {
            type: "button",
            className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
            onClick: () => {
              setOpenPopover(null);
              onNavigateSkills();
            },
            children: "\u6682\u65E0\u7ED8\u56FE\u6280\u80FD \xB7 \u524D\u5F80\u6280\u80FD\u5E93\u521B\u5EFA"
          }
        ) : `\u672A\u627E\u5230\u5339\u914D\u300C${skillQuery}\u300D\u7684\u6280\u80FD` })
      }
    ) : null,
    openPopover === "assets" ? /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-popover", role: "dialog", "aria-label": "\u9009\u62E9\u53C2\u8003\u7D20\u6750", children: [
      /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-popover-title", children: [
        /* @__PURE__ */ jsx9("span", { children: "\u53C2\u8003\u7D20\u6750" }),
        /* @__PURE__ */ jsxs9(
          "button",
          {
            type: "button",
            className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-xs",
            onClick: () => fileInputRef.current?.click(),
            children: [
              /* @__PURE__ */ jsx9(UploadIcon, { size: 12 }),
              "\u4E0A\u4F20\u672C\u5730\u56FE\u7247"
            ]
          }
        )
      ] }),
      assets.length > 0 ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-asset-grid", children: assets.slice(0, 9).map((asset) => {
        const src = resolveImageUrl?.(asset) || asset.thumbUrl || asset.imageUrl || "";
        return /* @__PURE__ */ jsxs9(
          "button",
          {
            type: "button",
            className: "dimo-draw-asset-pick",
            title: `\u5F15\u7528\u7D20\u6750\uFF1A${asset.title}`,
            onClick: () => {
              onAddAttachment({
                id: `att_${asset.id}`,
                kind: "asset",
                imageId: asset.id,
                blobId: asset.blobId,
                label: asset.title,
                previewUrl: src
              });
              setOpenPopover(null);
            },
            children: [
              src ? /* @__PURE__ */ jsx9("img", { src, alt: asset.title }) : /* @__PURE__ */ jsx9("div", { style: { aspectRatio: "16/10" } }),
              /* @__PURE__ */ jsx9("span", { children: asset.title })
            ]
          },
          asset.id
        );
      }) }) : /* @__PURE__ */ jsx9("div", { style: { fontSize: 12, color: "var(--draw-text-muted)", padding: "6px 2px" }, children: "\u7D20\u6750\u5E93\u6682\u65E0\u56FE\u7247\uFF0C\u53EF\u76F4\u63A5\u4E0A\u4F20\u672C\u5730\u56FE\u7247\u6216\u5728\u8F93\u5165\u6846\u4E2D Ctrl/Cmd+V \u7C98\u8D34\u622A\u56FE\u3002" })
    ] }) : null,
    pendingAttachments.length > 0 ? /* @__PURE__ */ jsxs9(
      "div",
      {
        className: `dimo-draw-attachment-drawer ${drawerCollapsed ? "is-collapsed" : ""}`,
        "aria-label": "\u5DF2\u5F15\u7528\u56FE\u7247\u9644\u4EF6",
        children: [
          /* @__PURE__ */ jsxs9(
            "button",
            {
              type: "button",
              className: "dimo-draw-drawer-handle-btn",
              "aria-expanded": !drawerCollapsed,
              "aria-label": drawerCollapsed ? "\u5C55\u5F00\u9644\u4EF6\u62BD\u5C49" : "\u6536\u8D77\u9644\u4EF6\u62BD\u5C49",
              title: drawerCollapsed ? "\u5C55\u5F00\u9644\u4EF6" : "\u6536\u8D77\u9644\u4EF6",
              onClick: () => setDrawerCollapsed((v) => !v),
              children: [
                /* @__PURE__ */ jsx9("span", { className: "dimo-draw-drawer-handle-bar", "aria-hidden": "true" }),
                drawerCollapsed ? /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-drawer-collapsed-meta dimo-draw-tnum", children: [
                  "\u9644\u4EF6 \xB7 ",
                  pendingAttachments.length
                ] }) : null
              ]
            }
          ),
          !drawerCollapsed ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-drawer-row", children: pendingAttachments.map((att) => {
            const thumb = att.annotatedPreviewDataUrl || att.previewUrl || att.dataUrl || "";
            return /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-drawer-card", title: att.label, children: [
              thumb ? /* @__PURE__ */ jsx9("img", { src: thumb, alt: att.label }) : null,
              /* @__PURE__ */ jsx9(
                "button",
                {
                  type: "button",
                  className: "dimo-draw-drawer-remove",
                  "aria-label": `\u79FB\u9664\u9644\u4EF6 ${att.label}`,
                  onClick: () => onRemoveAttachment(att.id),
                  children: /* @__PURE__ */ jsx9(XIcon, { size: 11 })
                }
              )
            ] }, att.id);
          }) }) : null
        ]
      }
    ) : null,
    /* @__PURE__ */ jsxs9(
      "div",
      {
        className: `dimo-draw-composer-box ${dragOver ? "drag-over" : ""}`,
        onDragOver: (e) => {
          e.preventDefault();
          setDragOver(true);
        },
        onDragLeave: () => setDragOver(false),
        onDrop: handleDrop,
        children: [
          batchOpen ? /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-batch-drawer", children: [
            /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-batch-head", children: [
              /* @__PURE__ */ jsx9("span", { children: "\u6279\u91CF\u7ED8\u56FE\u6E05\u5355\uFF08\u6BCF\u884C\u4E00\u7EC4\u63D0\u793A\u8BCD\uFF09" }),
              /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-tnum", children: [
                batchLines.length,
                " \u7EC4\u5F85\u751F\u6210"
              ] })
            ] }),
            /* @__PURE__ */ jsx9(
              "textarea",
              {
                className: "dimo-draw-batch-lines",
                placeholder: "\u51B7\u7070\u91D1\u5C5E\u673A\u8EAB\uFF0C\u6E05\u6668\u81EA\u7136\u4FA7\u5149\uFF0C\u6D45\u7070\u6C34\u6CE5\u53F0\u9762\n\u6696\u94F6\u9633\u6781\u6C27\u5316\u6750\u8D28\uFF0C\u9EC4\u660F\u7425\u73C0\u5149\u5F71\uFF0C\u80E1\u6843\u6728\u684C\u9762",
                value: batchText,
                onChange: (e) => setBatchText(e.target.value)
              }
            )
          ] }) : null,
          /* @__PURE__ */ jsx9(
            "div",
            {
              ref: editorRef,
              className: "dimo-draw-editor",
              role: "textbox",
              "aria-multiline": "true",
              "aria-label": "\u8F93\u5165\u753B\u9762\u63CF\u8FF0",
              contentEditable: true,
              suppressContentEditableWarning: true,
              "data-empty": text.length === 0 ? "true" : "false",
              "data-placeholder": "\u8F93\u5165\u753B\u9762\u63CF\u8FF0\uFF0C\u8F93\u5165 $ \u6216\u70B9\u4E0B\u65B9\u300C\u6280\u80FD\u300D\u5728\u5149\u6807\u5904\u63D2\u5165\u6280\u80FD Token\u2026",
              onInput: () => {
                captureCaretRange();
                emitEditorText();
                detectDollarTrigger();
              },
              onKeyDown: handleEditorKeyDown,
              onKeyUp: () => {
                captureCaretRange();
                detectDollarTrigger();
              },
              onMouseUp: captureCaretRange,
              onFocus: captureCaretRange,
              onPaste: handlePaste
            }
          ),
          /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-composer-bar", children: [
            /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-composer-tools", children: [
              /* @__PURE__ */ jsxs9(
                "button",
                {
                  type: "button",
                  className: `dimo-draw-tool-trigger ${openPopover === "assets" ? "active" : ""}`,
                  onClick: () => togglePopover("assets"),
                  title: "\u4ECE\u7D20\u6750\u5E93\u9009\u62E9\u6216\u4E0A\u4F20\u672C\u5730\u53C2\u8003\u56FE",
                  children: [
                    /* @__PURE__ */ jsx9(PlusIcon, { size: 13 }),
                    "\u7D20\u6750"
                  ]
                }
              ),
              /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-tool-anchor", children: [
                openPopover === "params" ? /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu", role: "menu", "aria-label": "\u7ED8\u753B\u914D\u7F6E", children: [
                  /* @__PURE__ */ jsx9("div", { className: "dimo-draw-param-menu-title", children: "\u7ED8\u753B\u914D\u7F6E" }),
                  /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu-item-wrap", children: [
                    /* @__PURE__ */ jsxs9(
                      "button",
                      {
                        type: "button",
                        role: "menuitem",
                        className: `dimo-draw-param-menu-row ${activeParamSection === "model" ? "active" : ""}`,
                        onClick: () => setActiveParamSection((s) => s === "model" ? null : "model"),
                        children: [
                          /* @__PURE__ */ jsx9("span", { children: "\u6A21\u578B" }),
                          /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-param-menu-val", children: [
                            /* @__PURE__ */ jsx9("span", { children: activeModel?.label ?? "\u672A\u914D\u7F6E" }),
                            /* @__PURE__ */ jsx9(ChevronRightIcon, { size: 12 })
                          ] })
                        ]
                      }
                    ),
                    activeParamSection === "model" ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-param-submenu", role: "menu", "aria-label": "\u9009\u62E9\u751F\u56FE\u6A21\u578B", children: enabledGroups.length > 0 ? enabledGroups.map(({ profile, models }) => /* @__PURE__ */ jsxs9("div", { children: [
                      /* @__PURE__ */ jsx9("div", { className: "dimo-draw-submenu-group-label", children: profile.name }),
                      models.map((m) => {
                        const selected = activeProfile?.id === profile.id && activeModel?.id === m.id;
                        return /* @__PURE__ */ jsxs9(
                          "button",
                          {
                            type: "button",
                            role: "menuitemradio",
                            "aria-checked": selected,
                            className: `dimo-draw-submenu-option ${selected ? "active" : ""}`,
                            onClick: () => {
                              handleModelSelect(`${profile.id}::${m.id}`);
                              setActiveParamSection(null);
                            },
                            children: [
                              /* @__PURE__ */ jsx9("span", { children: m.label }),
                              selected ? /* @__PURE__ */ jsx9(CheckIcon, { size: 12 }) : null
                            ]
                          },
                          `${profile.id}::${m.id}`
                        );
                      })
                    ] }, profile.id)) : /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-cta-box", children: [
                      /* @__PURE__ */ jsx9("span", { children: "\u5C1A\u672A\u914D\u7F6E\u53EF\u7528\u7684\u751F\u56FE\u6A21\u578B\u670D\u52A1\u5546\u3002" }),
                      /* @__PURE__ */ jsxs9(
                        "button",
                        {
                          type: "button",
                          className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                          onClick: () => {
                            setOpenPopover(null);
                            setActiveParamSection(null);
                            onOpenSettings();
                          },
                          children: [
                            /* @__PURE__ */ jsx9(SettingsIcon, { size: 13 }),
                            "\u524D\u5F80\u914D\u7F6E\u6A21\u578B API"
                          ]
                        }
                      )
                    ] }) }) : null
                  ] }),
                  /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu-item-wrap", children: [
                    /* @__PURE__ */ jsxs9(
                      "button",
                      {
                        type: "button",
                        role: "menuitem",
                        className: `dimo-draw-param-menu-row ${activeParamSection === "ratio" ? "active" : ""}`,
                        onClick: () => setActiveParamSection((s) => s === "ratio" ? null : "ratio"),
                        children: [
                          /* @__PURE__ */ jsx9("span", { children: "\u753B\u5E45\u6BD4\u4F8B" }),
                          /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-param-menu-val dimo-draw-tnum", children: [
                            /* @__PURE__ */ jsx9("span", { children: params.ratio }),
                            /* @__PURE__ */ jsx9(ChevronRightIcon, { size: 12 })
                          ] })
                        ]
                      }
                    ),
                    activeParamSection === "ratio" ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-param-submenu", role: "menu", "aria-label": "\u9009\u62E9\u753B\u5E45\u6BD4\u4F8B", children: /* @__PURE__ */ jsx9("div", { className: "dimo-draw-seg-grid", children: RATIO_OPTIONS.map((r) => {
                      const supported = !capabilities || capabilities.supportedRatios.includes(r);
                      return /* @__PURE__ */ jsx9(
                        "button",
                        {
                          type: "button",
                          disabled: !supported,
                          title: supported ? `\u753B\u5E45 ${r}` : `\u5F53\u524D\u6A21\u578B\u4E0D\u652F\u6301\u753B\u5E45 ${r}`,
                          className: `dimo-draw-seg-btn ${params.ratio === r ? "active" : ""}`,
                          onClick: () => {
                            onParamsChange({ ratio: r });
                            setActiveParamSection(null);
                          },
                          children: r
                        },
                        r
                      );
                    }) }) }) : null
                  ] }),
                  /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu-item-wrap", children: [
                    /* @__PURE__ */ jsxs9(
                      "button",
                      {
                        type: "button",
                        role: "menuitem",
                        className: `dimo-draw-param-menu-row ${activeParamSection === "resolution" ? "active" : ""}`,
                        onClick: () => setActiveParamSection((s) => s === "resolution" ? null : "resolution"),
                        children: [
                          /* @__PURE__ */ jsx9("span", { children: "\u8F93\u51FA\u5206\u8FA8\u7387" }),
                          /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-param-menu-val dimo-draw-tnum", children: [
                            /* @__PURE__ */ jsx9("span", { children: params.resolution }),
                            /* @__PURE__ */ jsx9(ChevronRightIcon, { size: 12 })
                          ] })
                        ]
                      }
                    ),
                    activeParamSection === "resolution" ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-param-submenu", role: "menu", "aria-label": "\u9009\u62E9\u8F93\u51FA\u5206\u8FA8\u7387", children: RESOLUTION_OPTIONS.map((res) => {
                      const supported = !capabilities || capabilities.supportedResolutions.includes(res);
                      const selected = params.resolution === res;
                      return /* @__PURE__ */ jsxs9(
                        "button",
                        {
                          type: "button",
                          disabled: !supported,
                          title: supported ? `\u5206\u8FA8\u7387 ${res}` : `\u5F53\u524D\u6A21\u578B\u4E0D\u652F\u6301 ${res}`,
                          className: `dimo-draw-submenu-option dimo-draw-tnum ${selected ? "active" : ""}`,
                          onClick: () => {
                            onParamsChange({ resolution: res });
                            setActiveParamSection(null);
                          },
                          children: [
                            /* @__PURE__ */ jsx9("span", { children: res }),
                            selected ? /* @__PURE__ */ jsx9(CheckIcon, { size: 12 }) : null
                          ]
                        },
                        res
                      );
                    }) }) : null
                  ] }),
                  /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu-item-wrap", children: [
                    /* @__PURE__ */ jsxs9(
                      "button",
                      {
                        type: "button",
                        role: "menuitem",
                        className: `dimo-draw-param-menu-row ${activeParamSection === "count" ? "active" : ""}`,
                        onClick: () => setActiveParamSection((s) => s === "count" ? null : "count"),
                        children: [
                          /* @__PURE__ */ jsx9("span", { children: "\u751F\u6210\u5F20\u6570" }),
                          /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-param-menu-val dimo-draw-tnum", children: [
                            /* @__PURE__ */ jsxs9("span", { children: [
                              params.count,
                              " \u5F20"
                            ] }),
                            /* @__PURE__ */ jsx9(ChevronRightIcon, { size: 12 })
                          ] })
                        ]
                      }
                    ),
                    activeParamSection === "count" ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-param-submenu", role: "menu", "aria-label": "\u9009\u62E9\u751F\u6210\u5F20\u6570", children: COUNT_OPTIONS.map((c) => {
                      const exceeds = capabilities ? c > capabilities.maxBatchCount : false;
                      const selected = params.count === c;
                      return /* @__PURE__ */ jsxs9(
                        "button",
                        {
                          type: "button",
                          className: `dimo-draw-submenu-option dimo-draw-tnum ${selected ? "active" : ""}`,
                          onClick: () => {
                            onParamsChange({ count: c });
                            setActiveParamSection(null);
                          },
                          children: [
                            /* @__PURE__ */ jsxs9("span", { children: [
                              c,
                              " \u5F20",
                              exceeds ? `\uFF08\u81EA\u52A8\u62C6\u6279\uFF09` : ""
                            ] }),
                            selected ? /* @__PURE__ */ jsx9(CheckIcon, { size: 12 }) : null
                          ]
                        },
                        c
                      );
                    }) }) : null
                  ] }),
                  /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu-item-wrap", children: [
                    /* @__PURE__ */ jsxs9(
                      "button",
                      {
                        type: "button",
                        role: "menuitem",
                        className: `dimo-draw-param-menu-row ${activeParamSection === "transparent" ? "active" : ""} ${!transparentSupported ? "disabled" : ""}`,
                        onClick: () => setActiveParamSection((s) => s === "transparent" ? null : "transparent"),
                        children: [
                          /* @__PURE__ */ jsx9("span", { children: "\u900F\u660E\u80CC\u666F" }),
                          /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-param-menu-val", children: [
                            /* @__PURE__ */ jsx9("span", { children: !transparentSupported ? "\u4E0D\u652F\u6301" : params.transparentBg ? "\u5F00\u542F" : "\u5173\u95ED" }),
                            /* @__PURE__ */ jsx9(ChevronRightIcon, { size: 12 })
                          ] })
                        ]
                      }
                    ),
                    activeParamSection === "transparent" ? /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-submenu", role: "menu", "aria-label": "\u900F\u660E\u80CC\u666F\u914D\u7F6E", children: [
                      /* @__PURE__ */ jsxs9("div", { className: `dimo-draw-param-inline ${!transparentSupported ? "disabled" : ""}`, children: [
                        /* @__PURE__ */ jsx9("span", { children: "PNG Alpha \u900F\u660E\u901A\u9053" }),
                        /* @__PURE__ */ jsx9(
                          "button",
                          {
                            type: "button",
                            role: "switch",
                            "aria-checked": Boolean(params.transparentBg && transparentSupported),
                            "aria-label": "\u900F\u660E\u80CC\u666F",
                            disabled: !transparentSupported,
                            className: `dimo-draw-switch ${params.transparentBg && transparentSupported ? "on" : ""}`,
                            onClick: () => onParamsChange({ transparentBg: !params.transparentBg })
                          }
                        )
                      ] }),
                      !transparentSupported ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-cap-note", children: "\u5F53\u524D\u6A21\u578B\u4E0D\u652F\u6301\u539F\u751F\u900F\u660E\u80CC\u666F\u3002" }) : null
                    ] }) : null
                  ] }),
                  /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu-item-wrap", children: [
                    /* @__PURE__ */ jsxs9(
                      "button",
                      {
                        type: "button",
                        role: "menuitem",
                        className: `dimo-draw-param-menu-row ${activeParamSection === "seed" ? "active" : ""} ${!seedSupported ? "disabled" : ""}`,
                        onClick: () => setActiveParamSection((s) => s === "seed" ? null : "seed"),
                        children: [
                          /* @__PURE__ */ jsx9("span", { children: "\u968F\u673A\u79CD\u5B50" }),
                          /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-param-menu-val dimo-draw-tnum", children: [
                            /* @__PURE__ */ jsx9("span", { children: !seedSupported ? "\u4E0D\u652F\u6301" : lockSeedOn && params.seed != null ? `#${params.seed}` : "\u968F\u673A" }),
                            /* @__PURE__ */ jsx9(ChevronRightIcon, { size: 12 })
                          ] })
                        ]
                      }
                    ),
                    activeParamSection === "seed" ? /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-submenu", role: "menu", "aria-label": "\u968F\u673A\u79CD\u5B50\u914D\u7F6E", children: [
                      /* @__PURE__ */ jsxs9("div", { className: `dimo-draw-param-inline ${!seedSupported ? "disabled" : ""}`, children: [
                        /* @__PURE__ */ jsx9("span", { children: "\u9501\u5B9A\u968F\u673A\u79CD\u5B50" }),
                        /* @__PURE__ */ jsx9(
                          "button",
                          {
                            type: "button",
                            role: "switch",
                            "aria-checked": Boolean(lockSeedOn && seedSupported),
                            "aria-label": "\u9501\u5B9A\u968F\u673A\u79CD\u5B50",
                            disabled: !seedSupported,
                            className: `dimo-draw-switch ${lockSeedOn && seedSupported ? "on" : ""}`,
                            onClick: () => {
                              if (lockSeedOn) {
                                onParamsChange({ lockSeed: false, seed: null });
                              } else {
                                const nextSeed = params.seed ?? Math.floor(1e4 + Math.random() * 89999);
                                onParamsChange({ lockSeed: true, seed: nextSeed });
                              }
                            }
                          }
                        )
                      ] }),
                      lockSeedOn && seedSupported ? /* @__PURE__ */ jsx9(
                        "input",
                        {
                          type: "number",
                          className: "dimo-draw-input dimo-draw-mono dimo-draw-tnum",
                          "aria-label": "\u968F\u673A\u79CD\u5B50\u6570\u503C",
                          placeholder: "\u8F93\u5165\u6574\u6570\u79CD\u5B50\uFF0C\u4F8B\u5982 84291",
                          value: params.seed ?? "",
                          onChange: (e) => {
                            const val = e.target.value.trim();
                            const parsed = val === "" ? null : Math.floor(Number(val));
                            onParamsChange({
                              lockSeed: true,
                              seed: parsed !== null && Number.isFinite(parsed) ? parsed : null
                            });
                          }
                        }
                      ) : null,
                      !seedSupported ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-cap-note", children: "\u5F53\u524D\u6A21\u578B\u4E0D\u652F\u6301\u56FA\u5B9A\u968F\u673A\u79CD\u5B50\u3002" }) : null
                    ] }) : null
                  ] }),
                  /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-menu-item-wrap", children: [
                    /* @__PURE__ */ jsxs9(
                      "button",
                      {
                        type: "button",
                        role: "menuitem",
                        className: `dimo-draw-param-menu-row ${activeParamSection === "editStrength" ? "active" : ""} ${!editSupported ? "disabled" : ""}`,
                        onClick: () => setActiveParamSection((s) => s === "editStrength" ? null : "editStrength"),
                        children: [
                          /* @__PURE__ */ jsx9("span", { children: "\u91CD\u7ED8\u5F3A\u5EA6" }),
                          /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-param-menu-val dimo-draw-tnum", children: [
                            /* @__PURE__ */ jsx9("span", { children: !editSupported ? "\u4E0D\u652F\u6301" : `${Math.round((params.editStrength ?? 0.7) * 100)}%` }),
                            /* @__PURE__ */ jsx9(ChevronRightIcon, { size: 12 })
                          ] })
                        ]
                      }
                    ),
                    activeParamSection === "editStrength" ? /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-submenu", role: "menu", "aria-label": "\u6539\u56FE\u91CD\u7ED8\u5F3A\u5EA6", children: [
                      /* @__PURE__ */ jsxs9("div", { className: "dimo-draw-param-label", children: [
                        /* @__PURE__ */ jsx9("span", { children: "Edit Strength" }),
                        /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-tnum", children: [
                          Math.round((params.editStrength ?? 0.7) * 100),
                          "%"
                        ] })
                      ] }),
                      /* @__PURE__ */ jsx9(
                        TahoeSlider,
                        {
                          min: 0.1,
                          max: 1,
                          step: 0.05,
                          disabled: !editSupported,
                          value: params.editStrength ?? 0.7,
                          onChange: (val) => onParamsChange({ editStrength: val }),
                          ariaLabel: "\u6539\u56FE\u91CD\u7ED8\u5F3A\u5EA6"
                        }
                      ),
                      !editSupported ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-cap-note", children: "\u5F53\u524D\u6A21\u578B\u4E0D\u652F\u6301\u56FE\u751F\u56FE\u6216\u5C40\u90E8\u91CD\u7ED8\u3002" }) : null
                    ] }) : null
                  ] }),
                  refUnsupported ? /* @__PURE__ */ jsx9("div", { className: "dimo-draw-cap-note", style: { margin: "4px 4px 2px" }, children: "\u5F53\u524D\u6A21\u578B\u4E0D\u652F\u6301\u57AB\u56FE\u53C2\u8003\uFF0C\u5EFA\u8BAE\u5207\u6362\u652F\u6301\u56FE\u751F\u56FE\u7684\u6A21\u578B\u3002" }) : null
                ] }) : null,
                /* @__PURE__ */ jsxs9(
                  "button",
                  {
                    type: "button",
                    className: `dimo-draw-tool-trigger ${openPopover === "params" ? "active" : ""}`,
                    onClick: () => togglePopover("params"),
                    title: "\u7ED8\u753B\u914D\u7F6E\uFF1A\u6A21\u578B\u3001\u753B\u5E45\u3001\u5206\u8FA8\u7387\u3001\u79CD\u5B50\u7B49\u53C2\u6570",
                    children: [
                      /* @__PURE__ */ jsx9(SlidersIcon, { size: 13 }),
                      /* @__PURE__ */ jsxs9("span", { className: "dimo-draw-tnum", children: [
                        params.ratio,
                        " \xB7 ",
                        params.resolution
                      ] })
                    ]
                  }
                )
              ] }),
              /* @__PURE__ */ jsxs9(
                "button",
                {
                  type: "button",
                  className: `dimo-draw-tool-trigger ${openPopover === "skills" ? "active" : ""}`,
                  onMouseDown: (e) => e.preventDefault(),
                  onClick: () => togglePopover("skills"),
                  title: "\u9009\u62E9\u79C1\u57DF\u7ED8\u56FE\u6280\u80FD\u5E76\u63D2\u5165\u5230\u5149\u6807\u4F4D\u7F6E\uFF08\u4E5F\u53EF\u76F4\u63A5\u8F93\u5165 $\uFF09",
                  children: [
                    /* @__PURE__ */ jsx9(SparklesIcon, { size: 13 }),
                    "\u6280\u80FD"
                  ]
                }
              ),
              /* @__PURE__ */ jsxs9(
                "button",
                {
                  type: "button",
                  className: `dimo-draw-tool-trigger ${batchOpen ? "active" : ""}`,
                  onClick: () => setBatchOpen((v) => !v),
                  title: "\u5C55\u5F00\u6279\u91CF\u751F\u56FE\u6E05\u5355",
                  children: [
                    /* @__PURE__ */ jsx9(GridIcon, { size: 13 }),
                    "\u6279\u91CF"
                  ]
                }
              )
            ] }),
            /* @__PURE__ */ jsxs9(
              "button",
              {
                type: "button",
                className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                disabled: !canSend,
                onClick: handleSubmit,
                children: [
                  "\u751F\u6210",
                  /* @__PURE__ */ jsx9(SendIcon, { size: 13 })
                ]
              }
            )
          ] })
        ]
      }
    )
  ] });
}

// plugins/draw/src/components/InfiniteCanvas.tsx
import { useCallback as useCallback5, useEffect as useEffect7, useMemo as useMemo6, useRef as useRef5, useState as useState10 } from "react";
import { Fragment as Fragment5, jsx as jsx10, jsxs as jsxs10 } from "react/jsx-runtime";
var MIN_ZOOM = 0.1;
var MAX_ZOOM = 2;
var NODE_WIDTH = 316;
var NODE_HEIGHT = 236;
var RIGHT_PAN_SLOP_PX = 2;
var MARQUEE_SLOP_PX = 3;
var DOT_BASE_GAP = 28;
function wrapTileOffset(offset, period) {
  const mod = (offset % period + period) % period;
  return mod - period;
}
function isMacPlatform() {
  if (typeof navigator === "undefined") return false;
  return /mac|iphone|ipad|ipod/i.test(navigator.platform || navigator.userAgent || "");
}
function clampZoom(z) {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, Math.round(z * 1e3) / 1e3));
}
function InfiniteCanvas({
  record,
  galleryById,
  resolveImageUrl,
  focusImageId,
  focusTrigger = 0,
  onSnapshotChange,
  onOpenAnnotator,
  onToggleStar,
  onOpenContextMenu,
  onBatchAction,
  children
}) {
  const [viewport, setViewport] = useState10(record.viewport);
  const [nodes, setNodes] = useState10(record.nodes);
  const [filter, setFilter] = useState10(record.canvasFilter ?? "all");
  const [batchSelectMode, setBatchSelectMode] = useState10(false);
  const [selectedIds, setSelectedIds] = useState10(() => /* @__PURE__ */ new Set());
  const [compareOpen, setCompareOpen] = useState10(false);
  const [compareSplit, setCompareSplit] = useState10(50);
  const [highlightId, setHighlightId] = useState10(null);
  const [spacePressed, setSpacePressed] = useState10(false);
  const [draggingNodeId, setDraggingNodeId] = useState10(null);
  const [marqueeRect, setMarqueeRect] = useState10(null);
  const canvasRef = useRef5(null);
  const worldRef = useRef5(null);
  const dotSvgRef = useRef5(null);
  const dotPatternRef = useRef5(null);
  const dotCircleRef = useRef5(null);
  const zoomLabelRef = useRef5(null);
  const dotPatternZoomRef = useRef5(Number.NaN);
  const viewportRef = useRef5(viewport);
  const nodesRef = useRef5(nodes);
  const selectedIdsRef = useRef5(selectedIds);
  const batchActionRef = useRef5(onBatchAction);
  const spacePressedRef = useRef5(false);
  const suppressContextMenuRef = useRef5(false);
  const persistTimerRef = useRef5(null);
  const wheelSyncTimerRef = useRef5(null);
  const pulseTimerRef = useRef5(null);
  const panStateRef = useRef5({
    active: false,
    button: 2,
    pointerId: null,
    captured: false,
    startX: 0,
    startY: 0,
    origVx: 0,
    origVy: 0,
    pendingX: 0,
    pendingY: 0,
    hasPending: false,
    rafId: null,
    moved: false
  });
  const dragNodeRef = useRef5({
    active: false,
    nodeId: "",
    imageId: "",
    startX: 0,
    startY: 0,
    origPositions: /* @__PURE__ */ new Map(),
    moved: false
  });
  const marqueeStateRef = useRef5({
    active: false,
    pointerId: null,
    startX: 0,
    startY: 0,
    additive: false,
    baseSelected: /* @__PURE__ */ new Set(),
    moved: false
  });
  nodesRef.current = nodes;
  selectedIdsRef.current = selectedIds;
  batchActionRef.current = onBatchAction;
  const applyViewportDom = useCallback5((nextVp) => {
    viewportRef.current = nextVp;
    const world = worldRef.current;
    if (world) {
      world.style.transform = `translate3d(${nextVp.x}px, ${nextVp.y}px, 0) scale(${nextVp.zoom})`;
    }
    const svg = dotSvgRef.current;
    if (svg) {
      const dotGap2 = Math.max(16, DOT_BASE_GAP * nextVp.zoom);
      if (dotPatternZoomRef.current !== nextVp.zoom) {
        dotPatternZoomRef.current = nextVp.zoom;
        const pad = Math.ceil(dotGap2);
        const radius = Math.max(0.65, Math.min(1.6, 0.9 * nextVp.zoom));
        const halfGap = dotGap2 / 2;
        const pattern = dotPatternRef.current;
        if (pattern) {
          pattern.setAttribute("width", String(dotGap2));
          pattern.setAttribute("height", String(dotGap2));
        }
        const circle = dotCircleRef.current;
        if (circle) {
          circle.setAttribute("cx", String(halfGap));
          circle.setAttribute("cy", String(halfGap));
          circle.setAttribute("r", String(radius));
        }
        svg.style.width = `calc(100% + ${pad}px)`;
        svg.style.height = `calc(100% + ${pad}px)`;
      }
      const modX = wrapTileOffset(nextVp.x, dotGap2);
      const modY = wrapTileOffset(nextVp.y, dotGap2);
      svg.style.transform = `translate3d(${modX}px, ${modY}px, 0)`;
    }
    if (zoomLabelRef.current) {
      zoomLabelRef.current.textContent = `${Math.round(nextVp.zoom * 100)}%`;
    }
  }, []);
  useEffect7(() => {
    dotPatternZoomRef.current = Number.NaN;
    applyViewportDom(record.viewport);
    setViewport(record.viewport);
    setNodes(record.nodes);
    setFilter(record.canvasFilter ?? "all");
    setSelectedIds(/* @__PURE__ */ new Set());
    setBatchSelectMode(false);
    setCompareOpen(false);
  }, [record.id, applyViewportDom]);
  useEffect7(() => {
    if (!dragNodeRef.current.active) {
      setNodes(record.nodes);
    }
    const validIds = new Set(record.nodes.map((n) => n.imageId));
    setSelectedIds((prev) => {
      if (prev.size === 0) return prev;
      let changed = false;
      const next = /* @__PURE__ */ new Set();
      for (const id of prev) {
        if (validIds.has(id)) next.add(id);
        else changed = true;
      }
      return changed ? next : prev;
    });
  }, [record.nodes]);
  useEffect7(() => {
    setFilter(record.canvasFilter ?? "all");
  }, [record.canvasFilter]);
  useEffect7(() => {
    return () => {
      if (persistTimerRef.current) clearTimeout(persistTimerRef.current);
      if (wheelSyncTimerRef.current) clearTimeout(wheelSyncTimerRef.current);
      if (pulseTimerRef.current) clearTimeout(pulseTimerRef.current);
      if (panStateRef.current.rafId !== null) {
        window.cancelAnimationFrame(panStateRef.current.rafId);
        panStateRef.current.rafId = null;
      }
    };
  }, []);
  const schedulePersist = useCallback5(
    (patch, immediate = false) => {
      if (persistTimerRef.current) clearTimeout(persistTimerRef.current);
      if (immediate) {
        onSnapshotChange(patch);
        return;
      }
      persistTimerRef.current = setTimeout(() => {
        onSnapshotChange(patch);
      }, 320);
    },
    [onSnapshotChange]
  );
  const visibleNodes = useMemo6(() => {
    return nodes.filter((node) => {
      if (node.hidden) return false;
      const item = galleryById[node.imageId];
      if (!item) return false;
      if (filter === "starred") return item.starred;
      return true;
    });
  }, [nodes, galleryById, filter]);
  const comparePair = useMemo6(() => {
    const selectedItems = Array.from(selectedIds).map((id) => galleryById[id]).filter((x) => Boolean(x));
    if (selectedItems.length >= 2) {
      return [selectedItems[0], selectedItems[1]];
    }
    const ordered = visibleNodes.map((n) => galleryById[n.imageId]).filter((x) => Boolean(x));
    if (ordered.length >= 2) {
      return [ordered[ordered.length - 2], ordered[ordered.length - 1]];
    }
    return null;
  }, [selectedIds, visibleNodes, galleryById]);
  const panToNode = useCallback5(
    (imageId) => {
      const target = nodesRef.current.find((n) => n.imageId === imageId);
      const container = canvasRef.current;
      if (!target || !container) return;
      const rect = container.getBoundingClientRect();
      const z = viewportRef.current.zoom;
      const w = target.width || NODE_WIDTH;
      const h = target.height || NODE_HEIGHT;
      const nextVp = {
        x: Math.round(rect.width / 2 - (target.x + w / 2) * z),
        y: Math.round(rect.height / 2 - (target.y + h / 2) * z),
        zoom: z
      };
      applyViewportDom(nextVp);
      setViewport(nextVp);
      schedulePersist({ viewport: nextVp });
      setHighlightId(imageId);
      if (pulseTimerRef.current) clearTimeout(pulseTimerRef.current);
      pulseTimerRef.current = setTimeout(() => setHighlightId(null), 1400);
    },
    [applyViewportDom, schedulePersist]
  );
  useEffect7(() => {
    if (!focusImageId) return;
    panToNode(focusImageId);
  }, [focusImageId, focusTrigger, panToNode]);
  useEffect7(() => {
    const isEditable = (target) => target instanceof HTMLElement && Boolean(target.closest('input, textarea, select, [contenteditable="true"]'));
    const onKeyDown = (e) => {
      if (isEditable(e.target)) return;
      if (e.code === "Space" && !e.repeat) {
        spacePressedRef.current = true;
        setSpacePressed(true);
      } else if (e.key === "Escape") {
        setSelectedIds(/* @__PURE__ */ new Set());
        setBatchSelectMode(false);
      } else if ((e.key === "Delete" || e.key === "Backspace") && !e.metaKey && !e.ctrlKey && !e.altKey && selectedIdsRef.current.size > 0) {
        if (canvasRef.current?.querySelector(".dimo-draw-anno-overlay")) return;
        if (document.querySelector(".dimo-draw-modal-backdrop")) return;
        e.preventDefault();
        const ids = Array.from(selectedIdsRef.current);
        setSelectedIds(/* @__PURE__ */ new Set());
        setBatchSelectMode(false);
        batchActionRef.current("delete", ids);
      }
    };
    const onKeyUp = (e) => {
      if (e.code === "Space") {
        spacePressedRef.current = false;
        setSpacePressed(false);
      }
    };
    const onBlur = () => {
      spacePressedRef.current = false;
      setSpacePressed(false);
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    };
  }, []);
  useEffect7(() => {
    const el = canvasRef.current;
    if (!el) return;
    const mac = isMacPlatform();
    const onWheel = (e) => {
      const target = e.target;
      if (target?.closest(".dimo-draw-anno-overlay, .dimo-draw-compare-float")) return;
      e.preventDefault();
      const current = viewportRef.current;
      let nextVp;
      if (e.ctrlKey || e.metaKey) {
        const rect = el.getBoundingClientRect();
        const mx = e.clientX - rect.left;
        const my = e.clientY - rect.top;
        const modeScale = e.deltaMode === 1 ? 0.05 : e.deltaMode ? 1 : 2e-3;
        const pinchBoost = e.ctrlKey && mac ? 10 : 1;
        const wheelDelta = -e.deltaY * modeScale * pinchBoost;
        const nextZoom = clampZoom(current.zoom * Math.pow(2, wheelDelta));
        nextVp = {
          x: Math.round(mx - (mx - current.x) / current.zoom * nextZoom),
          y: Math.round(my - (my - current.y) / current.zoom * nextZoom),
          zoom: nextZoom
        };
      } else {
        const dx = e.shiftKey && e.deltaX === 0 ? e.deltaY : e.deltaX;
        const dy = e.shiftKey && e.deltaX === 0 ? 0 : e.deltaY;
        nextVp = {
          ...current,
          x: Math.round(current.x - dx),
          y: Math.round(current.y - dy)
        };
      }
      applyViewportDom(nextVp);
      if (wheelSyncTimerRef.current) clearTimeout(wheelSyncTimerRef.current);
      wheelSyncTimerRef.current = setTimeout(() => {
        wheelSyncTimerRef.current = null;
        setViewport(viewportRef.current);
      }, 140);
      schedulePersist({ viewport: nextVp });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [applyViewportDom, schedulePersist]);
  const toggleSelect = (imageId) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(imageId)) next.delete(imageId);
      else next.add(imageId);
      return next;
    });
  };
  useEffect7(() => {
    const flushPendingPan = () => {
      const p = panStateRef.current;
      if (!p.hasPending) return;
      p.hasPending = false;
      applyViewportDom({
        ...viewportRef.current,
        x: p.pendingX,
        y: p.pendingY
      });
    };
    const endPan = () => {
      const p = panStateRef.current;
      if (!p.active) return;
      if (p.rafId !== null) {
        window.cancelAnimationFrame(p.rafId);
        p.rafId = null;
      }
      const moved = p.moved;
      const button = p.button;
      const capturedPointerId = p.captured ? p.pointerId : null;
      if (moved) {
        flushPendingPan();
      }
      p.active = false;
      p.captured = false;
      p.pointerId = null;
      p.hasPending = false;
      if (capturedPointerId !== null) {
        try {
          if (canvasRef.current?.hasPointerCapture?.(capturedPointerId)) {
            canvasRef.current.releasePointerCapture(capturedPointerId);
          }
        } catch {
        }
      }
      canvasRef.current?.removeAttribute("data-panning");
      if (moved) {
        if (button === 2) {
          suppressContextMenuRef.current = true;
          window.setTimeout(() => {
            suppressContextMenuRef.current = false;
          }, 120);
        }
        setViewport(viewportRef.current);
        schedulePersist({ viewport: viewportRef.current });
      }
    };
    const onWindowPointerMove = (e) => {
      const p = panStateRef.current;
      if (!p.active) return;
      if (p.pointerId !== null && e.pointerId !== p.pointerId) return;
      if (p.button === 2 && (e.buttons & 2) === 0) {
        endPan();
        return;
      }
      const dx = e.clientX - p.startX;
      const dy = e.clientY - p.startY;
      if (!p.moved) {
        if (Math.hypot(dx, dy) <= RIGHT_PAN_SLOP_PX) return;
        p.moved = true;
        canvasRef.current?.setAttribute("data-panning", "true");
        if (!p.captured && p.pointerId !== null) {
          p.captured = true;
          try {
            canvasRef.current?.setPointerCapture(p.pointerId);
          } catch {
            p.captured = false;
          }
        }
        p.pendingX = Math.round(p.origVx + dx);
        p.pendingY = Math.round(p.origVy + dy);
        p.hasPending = true;
        flushPendingPan();
        return;
      }
      p.pendingX = Math.round(p.origVx + dx);
      p.pendingY = Math.round(p.origVy + dy);
      p.hasPending = true;
      if (p.rafId === null) {
        p.rafId = window.requestAnimationFrame(() => {
          p.rafId = null;
          flushPendingPan();
        });
      }
    };
    const onWindowPointerUp = (e) => {
      const p = panStateRef.current;
      if (!p.active) return;
      if (p.pointerId !== null && e.pointerId !== p.pointerId) return;
      endPan();
    };
    window.addEventListener("pointermove", onWindowPointerMove, true);
    window.addEventListener("pointerup", onWindowPointerUp, true);
    window.addEventListener("pointercancel", onWindowPointerUp, true);
    window.addEventListener("blur", endPan);
    return () => {
      window.removeEventListener("pointermove", onWindowPointerMove, true);
      window.removeEventListener("pointerup", onWindowPointerUp, true);
      window.removeEventListener("pointercancel", onWindowPointerUp, true);
      window.removeEventListener("blur", endPan);
    };
  }, [applyViewportDom, schedulePersist]);
  const handlePointerDown = (e) => {
    const target = e.target;
    if (target?.closest(
      '.dimo-draw-dock, .dimo-draw-hud-tl, .dimo-draw-compare-float, .dimo-draw-anno-overlay, button, input, textarea, [role="menu"]'
    )) {
      return;
    }
    if (e.button === 2 || e.button === 0 && spacePressedRef.current) {
      if (e.button === 0) e.preventDefault();
      if (panStateRef.current.rafId !== null) {
        window.cancelAnimationFrame(panStateRef.current.rafId);
      }
      panStateRef.current = {
        active: true,
        button: e.button,
        pointerId: e.pointerId,
        captured: false,
        startX: e.clientX,
        startY: e.clientY,
        origVx: viewportRef.current.x,
        origVy: viewportRef.current.y,
        pendingX: viewportRef.current.x,
        pendingY: viewportRef.current.y,
        hasPending: false,
        rafId: null,
        moved: false
      };
      if (e.button === 0) {
        canvasRef.current?.setAttribute("data-panning", "true");
        panStateRef.current.captured = true;
        try {
          e.currentTarget.setPointerCapture(e.pointerId);
        } catch {
          panStateRef.current.captured = false;
        }
      }
      return;
    }
    if (e.button !== 0) return;
    canvasRef.current?.focus({ preventScroll: true });
    const nodeEl = target?.closest("[data-draw-node-id]");
    if (nodeEl) {
      const nodeId = nodeEl.dataset.drawNodeId || "";
      const found = nodesRef.current.find((n) => n.nodeId === nodeId);
      if (!found) return;
      const origPositions = /* @__PURE__ */ new Map();
      const inSelection = selectedIdsRef.current.has(found.imageId);
      if (inSelection && selectedIdsRef.current.size > 1) {
        for (const n of nodesRef.current) {
          if (selectedIdsRef.current.has(n.imageId)) {
            origPositions.set(n.nodeId, { x: n.x, y: n.y });
          }
        }
      } else {
        origPositions.set(found.nodeId, { x: found.x, y: found.y });
      }
      dragNodeRef.current = {
        active: true,
        nodeId: found.nodeId,
        imageId: found.imageId,
        startX: e.clientX,
        startY: e.clientY,
        origPositions,
        moved: false
      };
      setDraggingNodeId(found.nodeId);
      e.currentTarget.setPointerCapture(e.pointerId);
      return;
    }
    const rect = e.currentTarget.getBoundingClientRect();
    const sx = e.clientX - rect.left;
    const sy = e.clientY - rect.top;
    marqueeStateRef.current = {
      active: true,
      pointerId: e.pointerId,
      startX: sx,
      startY: sy,
      additive: e.ctrlKey || e.metaKey || e.shiftKey,
      baseSelected: new Set(selectedIdsRef.current),
      moved: false
    };
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const handlePointerMove = (e) => {
    if (panStateRef.current.active) return;
    if (dragNodeRef.current.active) {
      const d = dragNodeRef.current;
      const z = viewportRef.current.zoom;
      const dx = (e.clientX - d.startX) / z;
      const dy = (e.clientY - d.startY) / z;
      if (Math.abs(dx) > 3 || Math.abs(dy) > 3) {
        d.moved = true;
      }
      setNodes(
        (prev) => prev.map((n) => {
          const orig = d.origPositions.get(n.nodeId);
          if (!orig) return n;
          return { ...n, x: Math.round(orig.x + dx), y: Math.round(orig.y + dy) };
        })
      );
      return;
    }
    if (marqueeStateRef.current.active) {
      const m = marqueeStateRef.current;
      const rect = e.currentTarget.getBoundingClientRect();
      const cx = e.clientX - rect.left;
      const cy = e.clientY - rect.top;
      if (!m.moved && Math.hypot(cx - m.startX, cy - m.startY) <= MARQUEE_SLOP_PX) {
        return;
      }
      m.moved = true;
      const left = Math.min(m.startX, cx);
      const top = Math.min(m.startY, cy);
      const width = Math.abs(cx - m.startX);
      const height = Math.abs(cy - m.startY);
      setMarqueeRect({ left, top, width, height });
      const vp = viewportRef.current;
      const wx1 = (left - vp.x) / vp.zoom;
      const wy1 = (top - vp.y) / vp.zoom;
      const wx2 = (left + width - vp.x) / vp.zoom;
      const wy2 = (top + height - vp.y) / vp.zoom;
      const nextSelected = m.additive ? new Set(m.baseSelected) : /* @__PURE__ */ new Set();
      for (const n of nodesRef.current) {
        if (n.hidden) continue;
        const item = galleryById[n.imageId];
        if (!item) continue;
        if (filter === "starred" && !item.starred) continue;
        const nw = n.width || NODE_WIDTH;
        const nh = item.width > 0 && item.height > 0 ? Math.round(nw * (item.height / item.width)) : n.height || NODE_HEIGHT;
        const overlaps = n.x < wx2 && n.x + nw > wx1 && n.y < wy2 && n.y + nh > wy1;
        if (overlaps) nextSelected.add(n.imageId);
      }
      setSelectedIds(nextSelected);
    }
  };
  const handlePointerUp = (e) => {
    if (dragNodeRef.current.active) {
      const d = dragNodeRef.current;
      dragNodeRef.current.active = false;
      setDraggingNodeId(null);
      if (d.moved) {
        schedulePersist({ nodes: nodesRef.current }, true);
      } else if (e.ctrlKey || e.metaKey || e.shiftKey || batchSelectMode) {
        toggleSelect(d.imageId);
      } else {
        setSelectedIds(/* @__PURE__ */ new Set([d.imageId]));
      }
    }
    if (marqueeStateRef.current.active) {
      const m = marqueeStateRef.current;
      marqueeStateRef.current.active = false;
      setMarqueeRect(null);
      if (!m.moved && !m.additive) {
        setSelectedIds(/* @__PURE__ */ new Set());
      }
    }
  };
  const handleCanvasContextMenu = (e) => {
    e.preventDefault();
    if (suppressContextMenuRef.current) {
      e.stopPropagation();
      return;
    }
    if (selectedIdsRef.current.size > 0) {
      const selected = Array.from(selectedIdsRef.current);
      onOpenContextMenu(e, selected[0], { source: "canvas", selectedIds: selected });
    }
  };
  const zoomBy = (delta) => {
    const el = canvasRef.current;
    const current = viewportRef.current;
    const nextZoom = clampZoom(current.zoom + delta);
    if (!el) {
      const nextVp2 = { ...current, zoom: nextZoom };
      applyViewportDom(nextVp2);
      setViewport(nextVp2);
      schedulePersist({ viewport: nextVp2 });
      return;
    }
    const rect = el.getBoundingClientRect();
    const cx = rect.width / 2;
    const cy = rect.height / 2;
    const nextVp = {
      x: Math.round(cx - (cx - current.x) / current.zoom * nextZoom),
      y: Math.round(cy - (cy - current.y) / current.zoom * nextZoom),
      zoom: nextZoom
    };
    applyViewportDom(nextVp);
    setViewport(nextVp);
    schedulePersist({ viewport: nextVp });
  };
  const resetZoom = () => {
    const nextVp = { ...viewportRef.current, zoom: 1 };
    applyViewportDom(nextVp);
    setViewport(nextVp);
    schedulePersist({ viewport: nextVp });
  };
  const fitView = useCallback5(
    (targetNodes = visibleNodes) => {
      const el = canvasRef.current;
      if (!el || targetNodes.length === 0) return;
      const rect = el.getBoundingClientRect();
      const minX = Math.min(...targetNodes.map((n) => n.x));
      const minY = Math.min(...targetNodes.map((n) => n.y));
      const maxX = Math.max(...targetNodes.map((n) => n.x + (n.width || NODE_WIDTH)));
      const maxY = Math.max(...targetNodes.map((n) => n.y + (n.height || NODE_HEIGHT)));
      const bw = Math.max(NODE_WIDTH, maxX - minX);
      const bh = Math.max(NODE_HEIGHT, maxY - minY);
      const zoom = clampZoom(
        Math.min(1.1, Math.min((rect.width - 100) / bw, (rect.height - 150) / bh))
      );
      const nextVp = {
        x: Math.round((rect.width - bw * zoom) / 2 - minX * zoom),
        y: Math.round((rect.height - bh * zoom) / 2 - minY * zoom),
        zoom
      };
      applyViewportDom(nextVp);
      setViewport(nextVp);
      schedulePersist({ viewport: nextVp });
    },
    [applyViewportDom, visibleNodes, schedulePersist]
  );
  const autoArrange = () => {
    const gapX = 20;
    const gapY = 24;
    const maxCols = 4;
    let cursorX = 64;
    let cursorY = 64;
    let rowMaxH = 0;
    let col = 0;
    const arranged = nodesRef.current.map((n) => {
      const item = galleryById[n.imageId];
      const w = n.width || NODE_WIDTH;
      const h = item && item.width > 0 && item.height > 0 ? Math.round(w * (item.height / item.width)) : n.height || NODE_HEIGHT;
      if (col >= maxCols) {
        col = 0;
        cursorX = 64;
        cursorY += rowMaxH + gapY;
        rowMaxH = 0;
      }
      const nextNode = { ...n, x: Math.round(cursorX), y: Math.round(cursorY) };
      cursorX += w + gapX;
      rowMaxH = Math.max(rowMaxH, h);
      col += 1;
      return nextNode;
    });
    setNodes(arranged);
    schedulePersist({ nodes: arranged }, true);
    fitView(arranged);
  };
  const handleFilterChange = (nextFilter) => {
    setFilter(nextFilter);
    schedulePersist({ canvasFilter: nextFilter }, true);
  };
  const handleClearSelection = () => {
    setSelectedIds(/* @__PURE__ */ new Set());
    setBatchSelectMode(false);
  };
  const liveVp = viewportRef.current;
  const dotGap = Math.max(16, DOT_BASE_GAP * liveVp.zoom);
  const dotPad = Math.ceil(dotGap);
  const dotRadius = Math.max(0.65, Math.min(1.6, 0.9 * liveVp.zoom));
  const dotModX = wrapTileOffset(liveVp.x, dotGap);
  const dotModY = wrapTileOffset(liveVp.y, dotGap);
  const selectedList = Array.from(selectedIds);
  const showBatchDock = selectedList.length > 0;
  return /* @__PURE__ */ jsxs10(
    "section",
    {
      ref: canvasRef,
      tabIndex: -1,
      className: `dimo-draw-canvas ${spacePressed ? "space-pan" : ""} ${batchSelectMode ? "batch-mode" : ""}`,
      onPointerDown: handlePointerDown,
      onPointerMove: handlePointerMove,
      onPointerUp: handlePointerUp,
      onPointerCancel: handlePointerUp,
      onContextMenu: handleCanvasContextMenu,
      "aria-label": "\u65E0\u9650\u753B\u5E03",
      children: [
        /* @__PURE__ */ jsx10("div", { className: "dimo-draw-canvas-dots-wrap", "aria-hidden": "true", children: /* @__PURE__ */ jsxs10(
          "svg",
          {
            ref: dotSvgRef,
            className: "dimo-draw-canvas-dots",
            style: {
              width: `calc(100% + ${dotPad}px)`,
              height: `calc(100% + ${dotPad}px)`,
              transform: `translate3d(${dotModX}px, ${dotModY}px, 0)`
            },
            children: [
              /* @__PURE__ */ jsx10("defs", { children: /* @__PURE__ */ jsx10(
                "pattern",
                {
                  ref: dotPatternRef,
                  id: "dimo-draw-dot-pattern",
                  x: "0",
                  y: "0",
                  width: dotGap,
                  height: dotGap,
                  patternUnits: "userSpaceOnUse",
                  children: /* @__PURE__ */ jsx10("circle", { ref: dotCircleRef, cx: dotGap / 2, cy: dotGap / 2, r: dotRadius })
                }
              ) }),
              /* @__PURE__ */ jsx10("rect", { width: "100%", height: "100%", fill: "url(#dimo-draw-dot-pattern)" })
            ]
          }
        ) }),
        visibleNodes.length === 0 ? /* @__PURE__ */ jsxs10("div", { className: "dimo-draw-canvas-empty", children: [
          /* @__PURE__ */ jsx10("div", { style: { fontWeight: 500, color: "var(--draw-text-strong)" }, children: filter === "starred" ? "\u6682\u65E0\u5DF2\u6536\u85CF\u56FE\u7247" : "\u65E0\u9650\u753B\u5E03\u5DF2\u5C31\u7EEA" }),
          /* @__PURE__ */ jsx10("div", { children: filter === "starred" ? "\u53EF\u5207\u6362\u56DE\u300C\u5168\u90E8\u300D\u67E5\u770B\u672C\u8BB0\u5F55\u6240\u6709\u751F\u6210\u4EA7\u7269" : "\u5728\u53F3\u4FA7\u8F93\u5165\u753B\u9762\u63CF\u8FF0\uFF0C\u751F\u6210\u7684\u56FE\u7247\u5C06\u5E73\u94FA\u4E8E\u6B64\uFF1B\u53F3\u952E\u62D6\u52A8\u753B\u5E03\u3001\u5DE6\u952E\u6846\u9009\u3001Ctrl+\u6EDA\u8F6E\u7F29\u653E" })
        ] }) : null,
        /* @__PURE__ */ jsx10(
          "div",
          {
            ref: worldRef,
            className: "dimo-draw-canvas-world",
            style: {
              transform: `translate3d(${liveVp.x}px, ${liveVp.y}px, 0) scale(${liveVp.zoom})`
            },
            children: visibleNodes.map((node) => {
              const item = galleryById[node.imageId];
              if (!item) return null;
              const selected = selectedIds.has(item.id);
              const isHighlight = highlightId === item.id;
              const isDragging = draggingNodeId === node.nodeId;
              const imgUrl = resolveImageUrl(item);
              return /* @__PURE__ */ jsx10(
                "article",
                {
                  "data-draw-node-id": node.nodeId,
                  "data-image-id": item.id,
                  className: `dimo-draw-node ${selected ? "selected" : ""} ${isHighlight ? "highlight-pulse" : ""} ${isDragging ? "dragging" : ""}`,
                  style: {
                    left: `${node.x}px`,
                    top: `${node.y}px`,
                    width: `${node.width || NODE_WIDTH}px`
                  },
                  onDoubleClick: (e) => {
                    e.stopPropagation();
                    onOpenAnnotator(item.id);
                  },
                  onContextMenu: (e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    if (suppressContextMenuRef.current) return;
                    const targetIds = selectedIdsRef.current.has(item.id) && selectedIdsRef.current.size > 1 ? Array.from(selectedIdsRef.current) : [item.id];
                    onOpenContextMenu(e, item.id, { source: "canvas", selectedIds: targetIds });
                  },
                  children: /* @__PURE__ */ jsxs10("div", { className: "dimo-draw-node-media", children: [
                    imgUrl ? /* @__PURE__ */ jsx10("img", { src: imgUrl, alt: item.title, draggable: false }) : null,
                    /* @__PURE__ */ jsx10(
                      "button",
                      {
                        type: "button",
                        className: "dimo-draw-node-check",
                        "aria-label": selected ? `\u53D6\u6D88\u9009\u4E2D ${item.title}` : `\u9009\u4E2D ${item.title}`,
                        onClick: (e) => {
                          e.stopPropagation();
                          toggleSelect(item.id);
                        },
                        children: selected ? /* @__PURE__ */ jsx10(CheckIcon, { size: 12 }) : null
                      }
                    ),
                    /* @__PURE__ */ jsxs10(
                      "div",
                      {
                        className: "dimo-draw-node-actions",
                        onClick: (e) => e.stopPropagation(),
                        children: [
                          /* @__PURE__ */ jsxs10(
                            "button",
                            {
                              type: "button",
                              className: "dimo-draw-overlay-pill",
                              onClick: () => onOpenAnnotator(item.id),
                              children: [
                                /* @__PURE__ */ jsx10(AnnotateIcon, { size: 10 }),
                                "\u6807\u6CE8\u4FEE\u6539"
                              ]
                            }
                          ),
                          /* @__PURE__ */ jsx10(
                            "button",
                            {
                              type: "button",
                              className: "dimo-draw-overlay-pill dimo-draw-overlay-pill-icon",
                              "aria-label": item.starred ? "\u53D6\u6D88\u6536\u85CF" : "\u6536\u85CF",
                              onClick: () => onToggleStar(item.id),
                              children: /* @__PURE__ */ jsx10(StarIcon, { size: 10, filled: item.starred })
                            }
                          )
                        ]
                      }
                    )
                  ] })
                },
                node.nodeId
              );
            })
          }
        ),
        marqueeRect ? /* @__PURE__ */ jsx10(
          "div",
          {
            className: "dimo-draw-marquee",
            "aria-hidden": "true",
            style: {
              left: `${marqueeRect.left}px`,
              top: `${marqueeRect.top}px`,
              width: `${marqueeRect.width}px`,
              height: `${marqueeRect.height}px`
            }
          }
        ) : null,
        compareOpen ? /* @__PURE__ */ jsxs10(
          "div",
          {
            className: "dimo-draw-compare-float",
            role: "dialog",
            "aria-label": "\u7248\u672C\u5377\u5E18\u5BF9\u6BD4",
            onPointerDown: (e) => e.stopPropagation(),
            children: [
              /* @__PURE__ */ jsxs10("div", { className: "dimo-draw-compare-head", children: [
                /* @__PURE__ */ jsxs10("span", { style: { minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }, children: [
                  /* @__PURE__ */ jsx10("strong", { children: "\u7248\u672C\u5377\u5E18\u5BF9\u6BD4" }),
                  " ",
                  /* @__PURE__ */ jsx10("span", { style: { color: "var(--draw-text-muted)" }, children: comparePair ? `${comparePair[0].title} \u2194 ${comparePair[1].title}` : "\u753B\u5E03\u81F3\u5C11\u9700\u8981 2 \u5F20\u56FE\u7247\uFF08\u6216\u52FE\u9009 2 \u5F20\uFF09" })
                ] }),
                /* @__PURE__ */ jsx10(
                  "button",
                  {
                    type: "button",
                    className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
                    onClick: () => setCompareOpen(false),
                    children: "\u5173\u95ED"
                  }
                )
              ] }),
              comparePair ? /* @__PURE__ */ jsxs10("div", { className: "dimo-draw-compare-box", children: [
                /* @__PURE__ */ jsx10(
                  "img",
                  {
                    src: resolveImageUrl(comparePair[0]),
                    alt: comparePair[0].title,
                    className: "dimo-draw-compare-img"
                  }
                ),
                /* @__PURE__ */ jsx10(
                  "div",
                  {
                    className: "dimo-draw-compare-after",
                    style: { clipPath: `inset(0 0 0 ${compareSplit}%)` },
                    children: /* @__PURE__ */ jsx10(
                      "img",
                      {
                        src: resolveImageUrl(comparePair[1]),
                        alt: comparePair[1].title,
                        className: "dimo-draw-compare-img"
                      }
                    )
                  }
                ),
                /* @__PURE__ */ jsx10("div", { className: "dimo-draw-compare-line", style: { left: `${compareSplit}%` } }),
                /* @__PURE__ */ jsx10(
                  "input",
                  {
                    type: "range",
                    className: "dimo-draw-compare-range",
                    min: 5,
                    max: 95,
                    value: compareSplit,
                    "aria-label": "\u5BF9\u6BD4\u5206\u5272\u4F4D\u7F6E",
                    onChange: (e) => setCompareSplit(Number(e.target.value))
                  }
                )
              ] }) : null
            ]
          }
        ) : null,
        /* @__PURE__ */ jsx10("div", { className: "dimo-draw-dock", onPointerDown: (e) => e.stopPropagation(), children: !showBatchDock ? /* @__PURE__ */ jsxs10(Fragment5, { children: [
          /* @__PURE__ */ jsx10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn dimo-draw-dock-icon",
              title: "\u7F29\u5C0F",
              "aria-label": "\u7F29\u5C0F",
              onClick: () => zoomBy(-0.15),
              children: /* @__PURE__ */ jsx10(ZoomOutIcon, { size: 14 })
            }
          ),
          /* @__PURE__ */ jsxs10(
            "button",
            {
              ref: zoomLabelRef,
              type: "button",
              className: "dimo-draw-dock-btn dimo-draw-tnum",
              title: "\u91CD\u7F6E\u4E3A 100%",
              onClick: resetZoom,
              children: [
                Math.round(liveVp.zoom * 100),
                "%"
              ]
            }
          ),
          /* @__PURE__ */ jsx10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn dimo-draw-dock-icon",
              title: "\u653E\u5927",
              "aria-label": "\u653E\u5927",
              onClick: () => zoomBy(0.15),
              children: /* @__PURE__ */ jsx10(ZoomInIcon, { size: 14 })
            }
          ),
          /* @__PURE__ */ jsx10("span", { className: "dimo-draw-dock-sep" }),
          /* @__PURE__ */ jsxs10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn",
              title: "\u9002\u5E94\u5168\u90E8\u56FE\u7247",
              onClick: () => fitView(),
              children: [
                /* @__PURE__ */ jsx10(FitIcon, { size: 13 }),
                "\u9002\u5E94\u89C6\u56FE"
              ]
            }
          ),
          /* @__PURE__ */ jsxs10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn",
              title: "\u81EA\u52A8\u7F51\u683C\u6574\u7406\u753B\u5E03",
              onClick: autoArrange,
              children: [
                /* @__PURE__ */ jsx10(GridIcon, { size: 13 }),
                "\u81EA\u52A8\u6574\u7406"
              ]
            }
          ),
          /* @__PURE__ */ jsx10("span", { className: "dimo-draw-dock-sep" }),
          /* @__PURE__ */ jsx10(
            "button",
            {
              type: "button",
              className: `dimo-draw-dock-btn dimo-draw-dock-icon ${filter === "starred" ? "active" : ""}`,
              title: filter === "starred" ? "\u5F53\u524D\u4EC5\u663E\u793A\u5DF2\u6536\u85CF\uFF08\u70B9\u51FB\u663E\u793A\u5168\u90E8\uFF09" : "\u4EC5\u663E\u793A\u5DF2\u6536\u85CF",
              "aria-label": filter === "starred" ? "\u5207\u6362\u4E3A\u663E\u793A\u5168\u90E8\u56FE\u7247" : "\u5207\u6362\u4E3A\u4EC5\u663E\u793A\u5DF2\u6536\u85CF\u56FE\u7247",
              "aria-pressed": filter === "starred",
              onClick: () => handleFilterChange(filter === "starred" ? "all" : "starred"),
              children: /* @__PURE__ */ jsx10(StarIcon, { size: 14, filled: filter === "starred" })
            }
          ),
          /* @__PURE__ */ jsxs10(
            "button",
            {
              type: "button",
              className: `dimo-draw-dock-btn ${compareOpen ? "active" : ""}`,
              title: "\u5BF9\u6BD4\u4E24\u5F20\u56FE\u7247",
              onClick: () => setCompareOpen((v) => !v),
              children: [
                /* @__PURE__ */ jsx10(CompareIcon, { size: 13 }),
                "\u5BF9\u6BD4"
              ]
            }
          ),
          /* @__PURE__ */ jsxs10(
            "button",
            {
              type: "button",
              className: `dimo-draw-dock-btn ${batchSelectMode ? "active" : ""}`,
              title: "\u591A\u9009\u753B\u5E03\u56FE\u7247\u6279\u91CF\u64CD\u4F5C",
              onClick: () => {
                setBatchSelectMode((prev) => {
                  if (prev) setSelectedIds(/* @__PURE__ */ new Set());
                  return !prev;
                });
              },
              children: [
                /* @__PURE__ */ jsx10(BatchCheckIcon, { size: 13 }),
                "\u6279\u91CF\u6539\u56FE"
              ]
            }
          )
        ] }) : /* @__PURE__ */ jsxs10(Fragment5, { children: [
          /* @__PURE__ */ jsxs10(
            "span",
            {
              className: "dimo-draw-tnum",
              style: { fontSize: 12, fontWeight: 600, padding: "0 8px" },
              children: [
                "\u5DF2\u9009 ",
                selectedList.length,
                " \u5F20"
              ]
            }
          ),
          /* @__PURE__ */ jsx10(
            "button",
            {
              type: "button",
              className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
              style: { borderRadius: 9999 },
              onClick: () => {
                onBatchAction("batch-edit", selectedList);
                handleClearSelection();
              },
              children: "\u6539\u56FE"
            }
          ),
          /* @__PURE__ */ jsx10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn",
              onClick: () => {
                onBatchAction("upscale", selectedList);
                handleClearSelection();
              },
              children: "4K \u653E\u5927"
            }
          ),
          /* @__PURE__ */ jsx10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn",
              onClick: () => {
                onBatchAction("export", selectedList);
                handleClearSelection();
              },
              children: "\u5BFC\u51FA\u5230\u5DE5\u4F5C\u533A"
            }
          ),
          /* @__PURE__ */ jsx10("span", { className: "dimo-draw-dock-sep" }),
          /* @__PURE__ */ jsxs10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn dimo-draw-dock-btn-danger",
              title: "\u4ECE\u753B\u5E03\u5220\u9664\u6240\u9009\u56FE\u7247 (Delete / Backspace)",
              onClick: () => {
                onBatchAction("delete", selectedList);
                handleClearSelection();
              },
              children: [
                /* @__PURE__ */ jsx10(TrashIcon, { size: 13 }),
                "\u5220\u9664"
              ]
            }
          ),
          /* @__PURE__ */ jsx10(
            "button",
            {
              type: "button",
              className: "dimo-draw-dock-btn",
              onClick: handleClearSelection,
              children: "\u53D6\u6D88"
            }
          )
        ] }) }),
        children
      ]
    }
  );
}

// plugins/draw/src/components/StudioView.tsx
import { jsx as jsx11, jsxs as jsxs11 } from "react/jsx-runtime";
var INLINE_SKILL_TOKEN_REGEX2 = /(\$[\p{L}_][\p{L}\p{N}_-]*)/gu;
function renderMessageTextWithTokens(text) {
  if (!text) return null;
  const parts = text.split(INLINE_SKILL_TOKEN_REGEX2);
  return parts.map((part, idx) => {
    if (part.startsWith("$") && part.length > 1) {
      return /* @__PURE__ */ jsxs11("span", { className: "dimo-draw-skill-token", children: [
        /* @__PURE__ */ jsx11(SparklesIcon, { size: 11 }),
        /* @__PURE__ */ jsx11("span", { children: part })
      ] }, idx);
    }
    return /* @__PURE__ */ jsx11(React10.Fragment, { children: part }, idx);
  });
}
function formatMessageTime(iso) {
  if (!iso) return "\u521A\u521A";
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  const hh = String(dt.getHours()).padStart(2, "0");
  const mm = String(dt.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}
function collectMessageAnnotations(msg) {
  if (!msg.attachments || msg.attachments.length === 0) return [];
  const all = [];
  for (const att of msg.attachments) {
    if (Array.isArray(att.annotations)) {
      all.push(...att.annotations);
    }
  }
  return all;
}
var CHEVRON_DELAYS_MS = Array.from({ length: 9 }, (_, index) => {
  const row = Math.floor(index / 3);
  const col = index % 3;
  return (col + Math.abs(row - 1)) * 90;
});
function formatElapsed(elapsedMs) {
  const totalSeconds = Math.max(0, elapsedMs) / 1e3;
  if (totalSeconds < 60) return `${totalSeconds.toFixed(1)}s`;
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}m ${seconds.toFixed(1).padStart(4, "0")}s`;
}
function StreamGeneratingStatus({ label, startedAt }) {
  const [elapsedMs, setElapsedMs] = useState11(() => Math.max(0, Date.now() - startedAt));
  useEffect8(() => {
    const tick = () => setElapsedMs(Math.max(0, Date.now() - startedAt));
    tick();
    const id = window.setInterval(tick, 100);
    return () => window.clearInterval(id);
  }, [startedAt]);
  return /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-stream-generating", role: "status", "aria-live": "polite", "aria-label": label, children: [
    /* @__PURE__ */ jsx11("span", { className: "dimo-draw-pixel-grid", "aria-hidden": "true", children: CHEVRON_DELAYS_MS.map((delay, idx) => /* @__PURE__ */ jsx11(
      "span",
      {
        className: "dimo-draw-pixel-cell",
        style: { animationDelay: `${delay}ms` }
      },
      idx
    )) }),
    /* @__PURE__ */ jsx11("span", { className: "dimo-draw-shimmer-text", children: label }),
    /* @__PURE__ */ jsx11("span", { className: "dimo-draw-stream-elapsed dimo-draw-mono dimo-draw-tnum", children: formatElapsed(elapsedMs) })
  ] });
}
var CHAT_WIDTH_STORAGE_KEY = "dimo.draw.chatWidth";
var DEFAULT_CHAT_WIDTH = 400;
var MIN_CHAT_WIDTH = 320;
var MAX_CHAT_WIDTH = 680;
function loadStoredChatWidth() {
  if (typeof window === "undefined") return DEFAULT_CHAT_WIDTH;
  try {
    const raw = Number(window.localStorage.getItem(CHAT_WIDTH_STORAGE_KEY));
    if (Number.isFinite(raw) && raw >= MIN_CHAT_WIDTH && raw <= MAX_CHAT_WIDTH) {
      return Math.round(raw);
    }
  } catch {
  }
  return DEFAULT_CHAT_WIDTH;
}
function StudioView({
  record,
  config,
  gallery,
  skills,
  pendingAttachments,
  draftSkillIds,
  composerText,
  isGenerating = false,
  generatingInfo = null,
  focusImageId,
  focusTrigger = 0,
  annotatingImageId,
  resolveImageUrl,
  onRenameRecord,
  onCreateRecord,
  onOpenRecords,
  onOpenSkills,
  onOpenSettings,
  onUpdateParams,
  onSwitchProvider,
  onSnapshotChange,
  onComposerTextChange,
  onToggleDraftSkill,
  onAddAttachment,
  onRemoveAttachment,
  onClearAttachments,
  onSend,
  onOpenAnnotator,
  onSendAnnotations,
  onToggleStar,
  onOpenContextMenu,
  onReuseMessageParams,
  onRetryBatchItem,
  onBatchCanvasAction
}) {
  const { t } = useDrawI18n();
  const [editingTitle, setEditingTitle] = useState11(false);
  const [titleDraft, setTitleDraft] = useState11(record.title);
  const [pendingProviderId, setPendingProviderId] = useState11(null);
  const [localFocus, setLocalFocus] = useState11({
    id: null,
    trigger: 0
  });
  const [chatWidth, setChatWidth] = useState11(() => loadStoredChatWidth());
  const [isResizing, setIsResizing] = useState11(false);
  const studioRef = useRef6(null);
  const streamRef = useRef6(null);
  const resizeStateRef = useRef6(null);
  const handleResizePointerDown = (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    resizeStateRef.current = { startX: e.clientX, startWidth: chatWidth };
    setIsResizing(true);
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const handleResizePointerMove = (e) => {
    const st = resizeStateRef.current;
    if (!st) return;
    const deltaX = st.startX - e.clientX;
    const containerWidth = studioRef.current?.getBoundingClientRect().width ?? 1200;
    const maxAllowed = Math.min(MAX_CHAT_WIDTH, Math.max(MIN_CHAT_WIDTH, Math.floor(containerWidth * 0.58)));
    const nextWidth = Math.max(MIN_CHAT_WIDTH, Math.min(maxAllowed, Math.round(st.startWidth + deltaX)));
    setChatWidth(nextWidth);
  };
  const handleResizePointerUp = (e) => {
    if (!resizeStateRef.current) return;
    resizeStateRef.current = null;
    setIsResizing(false);
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
    }
    try {
      window.localStorage.setItem(CHAT_WIDTH_STORAGE_KEY, String(chatWidth));
    } catch {
    }
  };
  useEffect8(() => {
    setTitleDraft(record.title);
    setEditingTitle(false);
  }, [record.id, record.title]);
  useEffect8(() => {
    if (focusImageId) {
      setLocalFocus({ id: focusImageId, trigger: focusTrigger + 1 });
    }
  }, [focusImageId, focusTrigger]);
  useEffect8(() => {
    const el = streamRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [record.id, record.messages.length, Boolean(generatingInfo)]);
  const galleryById = useMemo7(() => {
    const map = {};
    for (const item of gallery) map[item.id] = item;
    return map;
  }, [gallery]);
  const assets = useMemo7(() => gallery.filter((g) => g.kind === "asset"), [gallery]);
  const enabledProviders = useMemo7(
    () => config.providerProfiles.filter((p) => p.enabled !== false),
    [config.providerProfiles]
  );
  const activeProvider = useMemo7(
    () => enabledProviders.find((p) => p.id === record.params.profileId) ?? enabledProviders[0] ?? null,
    [enabledProviders, record.params.profileId]
  );
  const pendingSwitchProvider = useMemo7(
    () => pendingProviderId ? enabledProviders.find((p) => p.id === pendingProviderId) ?? null : null,
    [enabledProviders, pendingProviderId]
  );
  const annotatingItem = annotatingImageId ? galleryById[annotatingImageId] ?? null : null;
  const commitTitle = () => {
    const trimmed = titleDraft.trim();
    setEditingTitle(false);
    if (trimmed && trimmed !== record.title) {
      onRenameRecord(trimmed);
    } else {
      setTitleDraft(record.title);
    }
  };
  const panToImage = (imageId) => {
    if (!imageId) return;
    setLocalFocus((prev) => ({ id: imageId, trigger: prev.trigger + 1 }));
  };
  return /* @__PURE__ */ jsxs11(
    "div",
    {
      ref: studioRef,
      className: `dimo-draw-studio ${isResizing ? "is-resizing" : ""}`,
      children: [
        /* @__PURE__ */ jsx11(
          InfiniteCanvas,
          {
            record,
            galleryById,
            resolveImageUrl: (item) => resolveImageUrl(item),
            focusImageId: localFocus.id,
            focusTrigger: localFocus.trigger,
            onSnapshotChange,
            onOpenAnnotator: (imgId) => onOpenAnnotator(imgId),
            onToggleStar,
            onOpenContextMenu,
            onBatchAction: onBatchCanvasAction,
            children: annotatingItem ? /* @__PURE__ */ jsx11(
              AnnotationOverlay,
              {
                image: annotatingItem,
                imageUrl: resolveImageUrl(annotatingItem),
                initialAnnotations: record.annotationDraft && record.annotationDraft.imageId === annotatingItem.id ? record.annotationDraft.annotations : void 0,
                onClose: () => onOpenAnnotator(null),
                onSendAnnotations
              }
            ) : null
          }
        ),
        /* @__PURE__ */ jsx11(
          "div",
          {
            role: "separator",
            "aria-orientation": "vertical",
            "aria-label": "\u62D6\u52A8\u8C03\u6574\u753B\u5E03\u4E0E\u4F1A\u8BDD\u680F\u5BBD\u5EA6",
            title: "\u62D6\u52A8\u8C03\u6574\u5BBD\u5EA6\uFF0C\u53CC\u51FB\u91CD\u7F6E",
            className: `dimo-draw-resizer ${isResizing ? "active" : ""}`,
            onPointerDown: handleResizePointerDown,
            onPointerMove: handleResizePointerMove,
            onPointerUp: handleResizePointerUp,
            onPointerCancel: handleResizePointerUp,
            onDoubleClick: () => {
              setChatWidth(DEFAULT_CHAT_WIDTH);
              try {
                window.localStorage.setItem(CHAT_WIDTH_STORAGE_KEY, String(DEFAULT_CHAT_WIDTH));
              } catch {
              }
            },
            children: /* @__PURE__ */ jsx11("span", { className: "dimo-draw-resizer-grip", "aria-hidden": "true" })
          }
        ),
        /* @__PURE__ */ jsxs11("aside", { className: "dimo-draw-chat", style: { width: `${chatWidth}px` }, children: [
          /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-chat-header", children: [
            /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-record-title-wrap", children: [
              /* @__PURE__ */ jsx11("span", { className: "dimo-draw-save-dot", title: "\u4F1A\u8BDD\u4E0E\u65E0\u9650\u753B\u5E03\u72B6\u6001\u5DF2\u81EA\u52A8\u4FDD\u5B58" }),
              editingTitle ? /* @__PURE__ */ jsx11(
                "input",
                {
                  type: "text",
                  className: "dimo-draw-record-title-input",
                  value: titleDraft,
                  autoFocus: true,
                  "aria-label": "\u7F16\u8F91\u7ED8\u753B\u8BB0\u5F55\u6807\u9898",
                  onChange: (e) => setTitleDraft(e.target.value),
                  onBlur: commitTitle,
                  onKeyDown: (e) => {
                    if (e.key === "Enter") commitTitle();
                    if (e.key === "Escape") {
                      setTitleDraft(record.title);
                      setEditingTitle(false);
                    }
                  }
                }
              ) : /* @__PURE__ */ jsx11(
                "button",
                {
                  type: "button",
                  className: "dimo-draw-record-title",
                  title: "\u70B9\u51FB\u91CD\u547D\u540D\u7ED8\u753B\u8BB0\u5F55",
                  onClick: () => setEditingTitle(true),
                  children: record.title
                }
              ),
              record.origin === "cli" ? /* @__PURE__ */ jsx11("span", { className: "dimo-draw-badge dimo-draw-badge-cli", children: "CLI \u5B50\u4EE3\u7406" }) : null
            ] }),
            /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-toolbar-group", children: [
              enabledProviders.length > 0 ? /* @__PURE__ */ jsx11(
                TahoeSelect,
                {
                  size: "sm",
                  align: "right",
                  className: "dimo-draw-header-provider-select",
                  ariaLabel: "\u9009\u62E9\u5F53\u524D\u751F\u56FE\u6A21\u578B\u670D\u52A1\u5546",
                  value: activeProvider?.id ?? "",
                  placeholder: t("noProviderConfigured"),
                  options: enabledProviders.map((p, idx) => ({
                    value: p.id,
                    label: p.name,
                    badge: idx === 0 ? t("defaultProviderBadge") : void 0
                  })),
                  onChange: (nextId) => {
                    if (nextId && nextId !== activeProvider?.id) {
                      setPendingProviderId(nextId);
                    }
                  }
                }
              ) : /* @__PURE__ */ jsxs11(
                "button",
                {
                  type: "button",
                  className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                  onClick: onOpenSettings,
                  children: [
                    /* @__PURE__ */ jsx11(SettingsIcon, { size: 12 }),
                    "\u914D\u7F6E\u670D\u52A1\u5546"
                  ]
                }
              ),
              /* @__PURE__ */ jsx11(
                "button",
                {
                  type: "button",
                  className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                  onClick: onOpenRecords,
                  children: "\u8BB0\u5F55"
                }
              ),
              /* @__PURE__ */ jsxs11(
                "button",
                {
                  type: "button",
                  className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                  onClick: onCreateRecord,
                  children: [
                    /* @__PURE__ */ jsx11(PlusIcon, { size: 12 }),
                    "\u65B0\u5EFA"
                  ]
                }
              )
            ] })
          ] }),
          /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-chat-stream", ref: streamRef, children: [
            record.messages.length === 0 && !generatingInfo ? /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-chat-empty", children: [
              "\u65B0\u65E0\u9650\u753B\u5E03\u5DF2\u5C31\u7EEA\u3002\u8F93\u5165\u753B\u9762\u63CF\u8FF0\uFF0C\u6216\u5728\u4E0B\u65B9\u914D\u7F6E\u53C2\u6570\u4E0E\u63D2\u5165",
              " ",
              /* @__PURE__ */ jsxs11("span", { className: "dimo-draw-skill-token", children: [
                /* @__PURE__ */ jsx11(SparklesIcon, { size: 11 }),
                /* @__PURE__ */ jsx11("span", { children: "$\u6280\u80FD" })
              ] }),
              " ",
              "Token \u540E\u5F00\u59CB\u7ED8\u5236\u3002"
            ] }) : record.messages.map((msg) => {
              if (msg.role === "system") {
                return /* @__PURE__ */ jsx11("div", { className: "dimo-draw-system-notice", role: "status", children: /* @__PURE__ */ jsx11("span", { className: "dimo-draw-system-notice-pill", children: msg.text }) }, msg.id);
              }
              if (msg.role === "user") {
                const annos = collectMessageAnnotations(msg);
                return /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-user-turn", children: [
                  msg.attachments && msg.attachments.length > 0 ? /* @__PURE__ */ jsx11("div", { className: "dimo-draw-sent-attachments", children: msg.attachments.map((att, idx) => {
                    const src = att.previewUrl || (att.annotatedPreviewBlobId ? resolveImageUrl(att.annotatedPreviewBlobId) : "") || (att.imageId && galleryById[att.imageId] ? resolveImageUrl(galleryById[att.imageId]) : "") || resolveImageUrl(att.blobId);
                    return /* @__PURE__ */ jsx11(
                      "button",
                      {
                        type: "button",
                        className: "dimo-draw-sent-thumb",
                        title: att.label,
                        onClick: () => panToImage(att.imageId),
                        children: src ? /* @__PURE__ */ jsx11("img", { src, alt: att.label }) : null
                      },
                      `${msg.id}_att_${idx}`
                    );
                  }) }) : null,
                  /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-msg-bubble", children: [
                    /* @__PURE__ */ jsx11("div", { children: renderMessageTextWithTokens(msg.text) }),
                    annos.length > 0 ? /* @__PURE__ */ jsx11("div", { className: "dimo-draw-anno-summary-list", children: annos.map((ann) => /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-anno-summary-item", children: [
                      /* @__PURE__ */ jsx11("span", { className: "dimo-draw-anno-num", children: ann.index }),
                      /* @__PURE__ */ jsx11("span", { children: ann.note })
                    ] }, ann.index)) }) : null
                  ] })
                ] }, msg.id);
              }
              const oc = msg.outputContainer;
              const showStatusBadge = oc && (oc.status === "running" || oc.status === "partial_failed" || oc.status === "failed");
              return /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-assistant", children: [
                !oc && msg.text ? /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-assistant-row", children: [
                  /* @__PURE__ */ jsx11("div", { className: "dimo-draw-msg-text", children: msg.text }),
                  /* @__PURE__ */ jsx11("span", { className: "dimo-draw-assistant-time dimo-draw-tnum", children: formatMessageTime(msg.createdAt) })
                ] }) : null,
                oc ? /* @__PURE__ */ jsxs11(
                  "div",
                  {
                    className: `dimo-draw-result-card ${oc.items.length === 1 ? "single" : ""}`,
                    children: [
                      showStatusBadge ? /* @__PURE__ */ jsx11("div", { className: "dimo-draw-result-status", children: oc.status === "running" ? /* @__PURE__ */ jsxs11("span", { className: "dimo-draw-badge dimo-draw-badge-cli dimo-draw-tnum", children: [
                        "\u751F\u6210\u4E2D ",
                        oc.completed,
                        "/",
                        oc.total
                      ] }) : oc.status === "partial_failed" ? /* @__PURE__ */ jsx11("span", { className: "dimo-draw-badge dimo-draw-badge-warn", children: "\u90E8\u5206\u5931\u8D25" }) : /* @__PURE__ */ jsx11("span", { className: "dimo-draw-badge dimo-draw-badge-danger", children: "\u751F\u6210\u5931\u8D25" }) }) : null,
                      /* @__PURE__ */ jsx11(
                        "div",
                        {
                          className: `dimo-draw-thumb-grid ${oc.items.length === 1 ? "single" : ""}`,
                          children: oc.items.map((item, idx) => {
                            if (item.status === "done" && item.imageId) {
                              const gal = galleryById[item.imageId];
                              const src = gal ? resolveImageUrl(gal) : "";
                              return /* @__PURE__ */ jsx11(
                                "button",
                                {
                                  type: "button",
                                  className: "dimo-draw-chat-thumb",
                                  title: "\u70B9\u51FB\u5728\u753B\u5E03\u4E2D\u5B9A\u4F4D \xB7 \u53F3\u952E\u66F4\u591A\u64CD\u4F5C",
                                  onClick: () => panToImage(item.imageId),
                                  onContextMenu: (e) => onOpenContextMenu(e, item.imageId),
                                  children: src ? /* @__PURE__ */ jsx11("img", { src, alt: gal?.title ?? "\u751F\u6210\u56FE\u7247" }) : null
                                },
                                `${oc.batchId}_${idx}`
                              );
                            }
                            if (item.status === "error") {
                              return /* @__PURE__ */ jsxs11(
                                "div",
                                {
                                  className: "dimo-draw-chat-thumb-state",
                                  children: [
                                    /* @__PURE__ */ jsx11("span", { style: { color: "var(--draw-status-danger)" }, children: item.errorMessage || "\u751F\u6210\u5931\u8D25" }),
                                    onRetryBatchItem ? /* @__PURE__ */ jsxs11(
                                      "button",
                                      {
                                        type: "button",
                                        className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-xs",
                                        onClick: () => onRetryBatchItem(msg.id, idx),
                                        children: [
                                          /* @__PURE__ */ jsx11(RefreshIcon, { size: 11 }),
                                          "\u91CD\u8BD5"
                                        ]
                                      }
                                    ) : null
                                  ]
                                },
                                `${oc.batchId}_${idx}`
                              );
                            }
                            return /* @__PURE__ */ jsx11(
                              "div",
                              {
                                className: "dimo-draw-chat-thumb-state dimo-draw-tnum",
                                children: /* @__PURE__ */ jsx11("span", { children: item.status === "running" ? "\u7ED8\u5236\u4E2D\u2026" : "\u6392\u961F\u4E2D\u2026" })
                              },
                              `${oc.batchId}_${idx}`
                            );
                          })
                        }
                      )
                    ]
                  }
                ) : null
              ] }, msg.id);
            }),
            generatingInfo ? /* @__PURE__ */ jsx11(
              StreamGeneratingStatus,
              {
                label: generatingInfo.label,
                startedAt: generatingInfo.startedAt
              }
            ) : null
          ] }),
          /* @__PURE__ */ jsx11(
            ComposerPanel,
            {
              text: composerText,
              params: record.params,
              providerProfiles: config.providerProfiles,
              skills,
              assets,
              draftSkillIds,
              pendingAttachments,
              isGenerating,
              resolveImageUrl: (item) => resolveImageUrl(item),
              onTextChange: onComposerTextChange,
              onParamsChange: onUpdateParams,
              onToggleDraftSkill,
              onAddAttachment,
              onRemoveAttachment,
              onClearAttachments,
              onSend,
              onNavigateSkills: onOpenSkills,
              onOpenSettings
            }
          )
        ] }),
        pendingSwitchProvider ? /* @__PURE__ */ jsx11(
          "div",
          {
            className: "dimo-draw-modal-backdrop",
            role: "dialog",
            "aria-modal": "true",
            "aria-label": t("switchProviderTitle"),
            onClick: () => setPendingProviderId(null),
            children: /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-modal", onClick: (e) => e.stopPropagation(), children: [
              /* @__PURE__ */ jsx11("div", { className: "dimo-draw-modal-title", children: t("switchProviderTitle") }),
              /* @__PURE__ */ jsx11("div", { className: "dimo-draw-modal-body", children: t("switchProviderConfirmMsg") }),
              /* @__PURE__ */ jsxs11("div", { className: "dimo-draw-modal-actions", children: [
                /* @__PURE__ */ jsx11(
                  "button",
                  {
                    type: "button",
                    className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                    onClick: () => setPendingProviderId(null),
                    children: t("cancel")
                  }
                ),
                /* @__PURE__ */ jsx11(
                  "button",
                  {
                    type: "button",
                    className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                    onClick: () => {
                      const targetId = pendingSwitchProvider.id;
                      setPendingProviderId(null);
                      onSwitchProvider(targetId);
                    },
                    children: t("switchProviderConfirmBtn")
                  }
                )
              ] })
            ] })
          }
        ) : null
      ]
    }
  );
}

// plugins/draw/src/components/TemplatesView.tsx
import { useEffect as useEffect9, useMemo as useMemo8, useState as useState12 } from "react";
import { jsx as jsx12, jsxs as jsxs12 } from "react/jsx-runtime";
function getTemplatePrompt(tpl) {
  return String(tpl.promptTemplate ?? tpl.prompt ?? "").trim();
}
function getTemplateRatio(tpl) {
  return String(tpl.defaultParams?.ratio ?? tpl.ratio ?? "16:9");
}
function getTemplateResolution(tpl) {
  const res = tpl.defaultParams?.resolution ?? tpl.resolution;
  return res === "1K" || res === "2K" || res === "4K" ? res : "2K";
}
function extractVariables(tpl) {
  const result = [];
  const seen = /* @__PURE__ */ new Set();
  const sourceList = Array.isArray(tpl.variableDefs) && tpl.variableDefs.length > 0 ? tpl.variableDefs : Array.isArray(tpl.variables) ? tpl.variables : [];
  for (const entry of sourceList) {
    if (typeof entry === "string") {
      const key = entry.trim();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      result.push({ key, label: key, placeholder: `\u8F93\u5165 ${key}\u2026`, defaultValue: "" });
    } else if (entry && typeof entry === "object" && entry.key) {
      const key = String(entry.key).trim();
      if (!key || seen.has(key)) continue;
      seen.add(key);
      result.push({
        key,
        label: String(entry.label || key),
        placeholder: String(entry.placeholder || `\u8F93\u5165 ${key}\u2026`),
        defaultValue: String(entry.defaultValue ?? "")
      });
    }
  }
  const promptText = getTemplatePrompt(tpl);
  const regex = /\{\{\s*([^{}]+?)\s*\}\}/gu;
  let match;
  while ((match = regex.exec(promptText)) !== null) {
    const key = match[1].trim();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    result.push({ key, label: key, placeholder: `\u8F93\u5165 ${key}\u2026`, defaultValue: "" });
  }
  return result;
}
function resolveItemUrl(item) {
  if (!item) return void 0;
  const ext = item;
  return ext.dataUrl || ext.thumbDataUrl || ext.thumbUrl || ext.imageUrl || void 0;
}
function TemplatesView({
  templates,
  skills,
  activeRecord,
  imageMap,
  onUseTemplate,
  onSaveTemplate,
  onDeleteTemplate,
  onNotify
}) {
  const [fillTarget, setFillTarget] = useState12(null);
  const [fillValues, setFillValues] = useState12({});
  const [promptInspectTarget, setPromptInspectTarget] = useState12(null);
  const [ctxMenu, setCtxMenu] = useState12(null);
  const [editorOpen, setEditorOpen] = useState12(false);
  const [editName, setEditName] = useState12("");
  const [editCategory, setEditCategory] = useState12("\u4EA7\u54C1\u89C6\u89C9");
  const [editDesc, setEditDesc] = useState12("");
  const [editPrompt, setEditPrompt] = useState12("");
  const [editRatio, setEditRatio] = useState12("16:9");
  const [editRes, setEditRes] = useState12("2K");
  const [editSkillIds, setEditSkillIds] = useState12([]);
  const [editPreviewUrl, setEditPreviewUrl] = useState12(void 0);
  const [saving, setSaving] = useState12(false);
  const skillById = useMemo8(() => {
    const map = {};
    for (const sk of skills) map[sk.id] = sk;
    return map;
  }, [skills]);
  useEffect9(() => {
    if (!ctxMenu) return;
    const onClose = () => setCtxMenu(null);
    const onKey = (e) => {
      if (e.key === "Escape") setCtxMenu(null);
    };
    window.addEventListener("click", onClose);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", onClose);
      window.removeEventListener("keydown", onKey);
    };
  }, [ctxMenu]);
  const openFromStudio = () => {
    const latestUserMsg = activeRecord?.messages ? [...activeRecord.messages].reverse().find((m) => m.role === "user") : void 0;
    const latestNode = activeRecord?.nodes?.length ? activeRecord.nodes[activeRecord.nodes.length - 1] : void 0;
    const coverItem = latestNode && imageMap ? imageMap[latestNode.imageId] : void 0;
    setEditName(activeRecord?.title ? `${activeRecord.title} \u6A21\u677F` : "\u65B0\u7ED8\u56FE\u6A21\u677F");
    setEditCategory("\u81EA\u5B9A\u4E49\u6A21\u677F");
    setEditDesc("");
    setEditPrompt(
      latestUserMsg?.text || "\u4E3A {{\u4E3B\u4F53\u540D\u79F0}} \u751F\u6210\u4E00\u5F20\u5177\u5907 {{\u6750\u8D28\u98CE\u683C}} \u8D28\u611F\u7684\u73B0\u4EE3\u4EA7\u54C1\u89C6\u89C9\u56FE\uFF0C\u6784\u56FE\u514B\u5236\u5229\u843D\u3002"
    );
    setEditRatio(activeRecord?.params?.ratio || "16:9");
    setEditRes(activeRecord?.params?.resolution || "2K");
    setEditSkillIds(Array.isArray(latestUserMsg?.skillIds) ? [...latestUserMsg.skillIds] : []);
    setEditPreviewUrl(resolveItemUrl(coverItem));
    setEditorOpen(true);
  };
  const handleStartWithTemplate = (tpl) => {
    const vars = extractVariables(tpl);
    if (vars.length === 0) {
      void onUseTemplate({ template: tpl, prompt: getTemplatePrompt(tpl), values: {} });
      return;
    }
    const defaults = {};
    for (const v of vars) defaults[v.key] = v.defaultValue;
    setFillValues(defaults);
    setFillTarget(tpl);
  };
  const handleConfirmFill = async () => {
    if (!fillTarget) return;
    const interpolated = interpolateTemplatePrompt(getTemplatePrompt(fillTarget), fillValues);
    setSaving(true);
    try {
      await onUseTemplate({ template: fillTarget, prompt: interpolated, values: fillValues });
      setFillTarget(null);
    } finally {
      setSaving(false);
    }
  };
  const handleSaveNewTemplate = async () => {
    if (!editName.trim() || !editPrompt.trim()) return;
    setSaving(true);
    try {
      await onSaveTemplate({
        name: editName.trim(),
        description: editDesc.trim(),
        category: editCategory.trim() || "\u901A\u7528",
        promptTemplate: editPrompt.trim(),
        previewImageUrl: editPreviewUrl,
        defaultParams: {
          ratio: editRatio,
          resolution: editRes,
          count: activeRecord?.params?.count ?? 2,
          transparentBg: Boolean(activeRecord?.params?.transparentBg)
        },
        skillIds: editSkillIds
      });
      setEditorOpen(false);
    } finally {
      setSaving(false);
    }
  };
  const handleCopyPrompt = async (tpl) => {
    const promptText = getTemplatePrompt(tpl);
    try {
      await navigator.clipboard.writeText(promptText);
      onNotify?.("\u5DF2\u590D\u5236\u6A21\u677F\u63D0\u793A\u8BCD");
    } catch {
      onNotify?.("\u590D\u5236\u5931\u8D25\uFF0C\u8BF7\u624B\u52A8\u9009\u4E2D\u590D\u5236");
    }
  };
  const handleOpenTemplateMenu = (e, tpl) => {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.min(e.clientX, Math.max(8, window.innerWidth - 224));
    const y = Math.min(e.clientY, Math.max(8, window.innerHeight - 150));
    setCtxMenu({ x, y, template: tpl });
  };
  const fillTargetVars = fillTarget ? extractVariables(fillTarget) : [];
  const liveFillPreview = fillTarget ? interpolateTemplatePrompt(getTemplatePrompt(fillTarget), fillValues) : "";
  return /* @__PURE__ */ jsxs12("div", { className: "dimo-draw-page-scroll", children: [
    /* @__PURE__ */ jsxs12("div", { className: "dimo-draw-page-header", children: [
      /* @__PURE__ */ jsxs12("div", { children: [
        /* @__PURE__ */ jsx12("div", { className: "dimo-draw-page-title", children: "\u6A21\u677F\u5E93" }),
        /* @__PURE__ */ jsx12("div", { className: "dimo-draw-page-sub", children: "\u53F3\u952E\u4EFB\u610F\u6A21\u677F\u56FE\u7247\u53EF\u67E5\u770B\u63D0\u793A\u8BCD\u6216\u4EE5\u8BE5\u6A21\u677F\u5F00\u59CB\u7ED8\u753B" })
      ] }),
      /* @__PURE__ */ jsxs12(
        "button",
        {
          type: "button",
          onClick: openFromStudio,
          className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
          children: [
            /* @__PURE__ */ jsx12(PlusIcon, { size: 12 }),
            "\u4ECE\u5F53\u524D\u753B\u5BA4\u4FDD\u5B58"
          ]
        }
      )
    ] }),
    editorOpen ? /* @__PURE__ */ jsxs12(
      "div",
      {
        className: "dimo-draw-settings-card",
        style: { padding: 16, marginBottom: 16, display: "flex", flexDirection: "column", gap: 11 },
        children: [
          /* @__PURE__ */ jsxs12("div", { style: { display: "flex", justifyContent: "space-between", alignItems: "center" }, children: [
            /* @__PURE__ */ jsx12("span", { style: { fontSize: 13, fontWeight: 600 }, children: "\u4FDD\u5B58\u4E3A\u53EF\u590D\u7528\u6A21\u677F" }),
            /* @__PURE__ */ jsx12(
              "button",
              {
                type: "button",
                onClick: () => setEditorOpen(false),
                className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
                children: "\u53D6\u6D88"
              }
            )
          ] }),
          /* @__PURE__ */ jsxs12("div", { style: { display: "grid", gridTemplateColumns: "2fr 1fr 1fr 1fr", gap: 10 }, children: [
            /* @__PURE__ */ jsxs12("label", { className: "dimo-draw-form-field", children: [
              /* @__PURE__ */ jsx12("span", { children: "\u6A21\u677F\u540D\u79F0" }),
              /* @__PURE__ */ jsx12(
                "input",
                {
                  type: "text",
                  value: editName,
                  onChange: (e) => setEditName(e.target.value),
                  className: "dimo-draw-settings-input"
                }
              )
            ] }),
            /* @__PURE__ */ jsxs12("label", { className: "dimo-draw-form-field", children: [
              /* @__PURE__ */ jsx12("span", { children: "\u5206\u7C7B" }),
              /* @__PURE__ */ jsx12(
                "input",
                {
                  type: "text",
                  value: editCategory,
                  onChange: (e) => setEditCategory(e.target.value),
                  className: "dimo-draw-settings-input"
                }
              )
            ] }),
            /* @__PURE__ */ jsxs12("div", { className: "dimo-draw-form-field", children: [
              /* @__PURE__ */ jsx12("span", { children: "\u753B\u5E45\u6BD4\u4F8B" }),
              /* @__PURE__ */ jsx12(
                TahoeSelect,
                {
                  value: editRatio,
                  ariaLabel: "\u753B\u5E45\u6BD4\u4F8B",
                  options: ASPECT_RATIOS.map((r) => ({ value: r, label: r })),
                  onChange: setEditRatio
                }
              )
            ] }),
            /* @__PURE__ */ jsxs12("div", { className: "dimo-draw-form-field", children: [
              /* @__PURE__ */ jsx12("span", { children: "\u5206\u8FA8\u7387" }),
              /* @__PURE__ */ jsx12(
                TahoeSelect,
                {
                  value: editRes,
                  ariaLabel: "\u5206\u8FA8\u7387",
                  options: RESOLUTIONS.map((r) => ({ value: r, label: r })),
                  onChange: (val) => setEditRes(val)
                }
              )
            ] })
          ] }),
          /* @__PURE__ */ jsxs12("label", { className: "dimo-draw-form-field", children: [
            /* @__PURE__ */ jsxs12("span", { children: [
              "\u63D0\u793A\u8BCD\u9AA8\u67B6\uFF08\u4F7F\u7528 ",
              "{{\u53D8\u91CF\u540D}}",
              " \u5B9A\u4E49\u5FEB\u901F\u586B\u5145\u69FD\u4F4D\uFF09"
            ] }),
            /* @__PURE__ */ jsx12(
              "textarea",
              {
                value: editPrompt,
                onChange: (e) => setEditPrompt(e.target.value),
                rows: 3,
                className: "dimo-draw-settings-textarea"
              }
            )
          ] }),
          skills.length > 0 ? /* @__PURE__ */ jsxs12("div", { style: { display: "flex", flexDirection: "column", gap: 6 }, children: [
            /* @__PURE__ */ jsx12("span", { style: { fontSize: 11, color: "var(--draw-text-muted)" }, children: "\u7ED1\u5B9A\u79C1\u57DF\u7ED8\u56FE\u6280\u80FD\uFF08$Token\uFF09" }),
            /* @__PURE__ */ jsx12("div", { style: { display: "flex", flexWrap: "wrap", gap: 6 }, children: skills.map((sk) => {
              const selected = editSkillIds.includes(sk.id);
              return /* @__PURE__ */ jsxs12(
                "button",
                {
                  type: "button",
                  onClick: () => setEditSkillIds(
                    (prev) => prev.includes(sk.id) ? prev.filter((x) => x !== sk.id) : [...prev, sk.id]
                  ),
                  className: selected ? "dimo-draw-skill-token" : "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-xs",
                  style: { cursor: "pointer", height: 24, padding: "0 8px" },
                  children: [
                    "$",
                    sk.name
                  ]
                },
                sk.id
              );
            }) })
          ] }) : null,
          /* @__PURE__ */ jsxs12("div", { style: { display: "flex", justifyContent: "flex-end", gap: 8 }, children: [
            /* @__PURE__ */ jsx12(
              "button",
              {
                type: "button",
                onClick: () => setEditorOpen(false),
                className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                children: "\u53D6\u6D88"
              }
            ),
            /* @__PURE__ */ jsx12(
              "button",
              {
                type: "button",
                disabled: saving || !editName.trim() || !editPrompt.trim(),
                onClick: () => void handleSaveNewTemplate(),
                className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                children: saving ? "\u4FDD\u5B58\u4E2D\u2026" : "\u4FDD\u5B58\u6A21\u677F"
              }
            )
          ] })
        ]
      }
    ) : null,
    /* @__PURE__ */ jsx12("div", { className: "dimo-draw-masonry-grid", children: templates.map((rawTpl) => {
      const tpl = rawTpl;
      const coverSrc = resolveTemplateCoverUrl(tpl);
      return /* @__PURE__ */ jsx12(
        "div",
        {
          className: "dimo-draw-media-tile dimo-draw-template-tile",
          onContextMenu: (e) => handleOpenTemplateMenu(e, tpl),
          onDoubleClick: () => handleStartWithTemplate(tpl),
          children: /* @__PURE__ */ jsx12("img", { src: coverSrc, alt: "", loading: "lazy", draggable: false })
        },
        tpl.id
      );
    }) }),
    ctxMenu ? /* @__PURE__ */ jsxs12(
      "div",
      {
        role: "menu",
        className: "dimo-draw-ctx-menu",
        style: { top: `${ctxMenu.y}px`, left: `${ctxMenu.x}px` },
        onClick: (e) => e.stopPropagation(),
        children: [
          /* @__PURE__ */ jsxs12(
            "button",
            {
              type: "button",
              role: "menuitem",
              className: "dimo-draw-ctx-item",
              onClick: () => {
                const target = ctxMenu.template;
                setCtxMenu(null);
                setPromptInspectTarget(target);
              },
              children: [
                /* @__PURE__ */ jsx12(CopyIcon, { size: 13 }),
                "\u67E5\u770B\u63D0\u793A\u8BCD"
              ]
            }
          ),
          /* @__PURE__ */ jsxs12(
            "button",
            {
              type: "button",
              role: "menuitem",
              className: "dimo-draw-ctx-item",
              onClick: () => {
                const target = ctxMenu.template;
                setCtxMenu(null);
                handleStartWithTemplate(target);
              },
              children: [
                /* @__PURE__ */ jsx12(SparklesIcon, { size: 13 }),
                "\u4EE5\u8BE5\u6A21\u677F\u5F00\u59CB\u7ED8\u753B"
              ]
            }
          ),
          /* @__PURE__ */ jsx12("div", { className: "dimo-draw-ctx-sep" }),
          /* @__PURE__ */ jsxs12(
            "button",
            {
              type: "button",
              role: "menuitem",
              className: "dimo-draw-ctx-item",
              style: { color: "var(--draw-status-danger)" },
              onClick: () => {
                const id = ctxMenu.template.id;
                setCtxMenu(null);
                void onDeleteTemplate(id);
              },
              children: [
                /* @__PURE__ */ jsx12(TrashIcon, { size: 13 }),
                "\u5220\u9664\u6A21\u677F"
              ]
            }
          )
        ]
      }
    ) : null,
    promptInspectTarget ? /* @__PURE__ */ jsx12(
      "div",
      {
        className: "dimo-draw-modal-backdrop",
        role: "dialog",
        "aria-modal": "true",
        "aria-label": "\u67E5\u770B\u6A21\u677F\u63D0\u793A\u8BCD",
        onClick: () => setPromptInspectTarget(null),
        children: /* @__PURE__ */ jsxs12(
          "div",
          {
            className: "dimo-draw-modal",
            style: { width: "min(480px, 100%)" },
            onClick: (e) => e.stopPropagation(),
            children: [
              /* @__PURE__ */ jsxs12("div", { style: { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }, children: [
                /* @__PURE__ */ jsx12("div", { className: "dimo-draw-modal-title", children: promptInspectTarget.name }),
                /* @__PURE__ */ jsx12(
                  "button",
                  {
                    type: "button",
                    className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
                    "aria-label": "\u5173\u95ED",
                    onClick: () => setPromptInspectTarget(null),
                    children: /* @__PURE__ */ jsx12(XIcon, { size: 14 })
                  }
                )
              ] }),
              /* @__PURE__ */ jsxs12("div", { style: { display: "flex", flexWrap: "wrap", gap: 6, alignItems: "center" }, children: [
                /* @__PURE__ */ jsxs12("span", { className: "dimo-draw-badge dimo-draw-tnum", children: [
                  getTemplateRatio(promptInspectTarget),
                  " \xB7 ",
                  getTemplateResolution(promptInspectTarget)
                ] }),
                (promptInspectTarget.skillIds ?? []).map((sid) => /* @__PURE__ */ jsxs12("span", { className: "dimo-draw-skill-token", children: [
                  /* @__PURE__ */ jsx12(SparklesIcon, { size: 11 }),
                  /* @__PURE__ */ jsxs12("span", { children: [
                    "$",
                    skillById[sid]?.name ?? sid
                  ] })
                ] }, sid))
              ] }),
              /* @__PURE__ */ jsx12("div", { className: "dimo-draw-prompt-preview-box", children: getTemplatePrompt(promptInspectTarget) }),
              /* @__PURE__ */ jsxs12("div", { className: "dimo-draw-modal-actions", children: [
                /* @__PURE__ */ jsxs12(
                  "button",
                  {
                    type: "button",
                    className: "dimo-draw-btn dimo-draw-btn-secondary dimo-draw-btn-sm",
                    onClick: () => void handleCopyPrompt(promptInspectTarget),
                    children: [
                      /* @__PURE__ */ jsx12(CopyIcon, { size: 12 }),
                      "\u590D\u5236\u63D0\u793A\u8BCD"
                    ]
                  }
                ),
                /* @__PURE__ */ jsxs12(
                  "button",
                  {
                    type: "button",
                    className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                    onClick: () => {
                      const target = promptInspectTarget;
                      setPromptInspectTarget(null);
                      handleStartWithTemplate(target);
                    },
                    children: [
                      /* @__PURE__ */ jsx12(SparklesIcon, { size: 12 }),
                      "\u4EE5\u8BE5\u6A21\u677F\u5F00\u59CB\u7ED8\u753B"
                    ]
                  }
                )
              ] })
            ]
          }
        )
      }
    ) : null,
    fillTarget ? /* @__PURE__ */ jsx12(
      "div",
      {
        className: "dimo-draw-modal-backdrop",
        role: "dialog",
        "aria-modal": "true",
        "aria-label": `\u586B\u5145\u6A21\u677F\u53D8\u91CF\uFF1A${fillTarget.name}`,
        onClick: () => setFillTarget(null),
        children: /* @__PURE__ */ jsxs12(
          "div",
          {
            className: "dimo-draw-modal",
            style: { width: "min(500px, 100%)" },
            onClick: (e) => e.stopPropagation(),
            children: [
              /* @__PURE__ */ jsxs12("div", { style: { display: "flex", justifyContent: "space-between", alignItems: "center" }, children: [
                /* @__PURE__ */ jsxs12("div", { children: [
                  /* @__PURE__ */ jsx12("div", { className: "dimo-draw-modal-title", children: fillTarget.name }),
                  /* @__PURE__ */ jsxs12("div", { className: "dimo-draw-settings-desc dimo-draw-tnum", children: [
                    getTemplateRatio(fillTarget),
                    " \xB7 ",
                    getTemplateResolution(fillTarget)
                  ] })
                ] }),
                /* @__PURE__ */ jsx12(
                  "button",
                  {
                    type: "button",
                    onClick: () => setFillTarget(null),
                    className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs",
                    "aria-label": "\u5173\u95ED",
                    children: /* @__PURE__ */ jsx12(XIcon, { size: 14 })
                  }
                )
              ] }),
              /* @__PURE__ */ jsx12("div", { style: { display: "flex", flexDirection: "column", gap: 9 }, children: fillTargetVars.map((v) => /* @__PURE__ */ jsxs12("label", { className: "dimo-draw-form-field", children: [
                /* @__PURE__ */ jsx12("span", { children: v.label }),
                /* @__PURE__ */ jsx12(
                  "input",
                  {
                    type: "text",
                    value: fillValues[v.key] ?? "",
                    placeholder: v.placeholder,
                    onChange: (e) => setFillValues((prev) => ({ ...prev, [v.key]: e.target.value })),
                    className: "dimo-draw-settings-input"
                  }
                )
              ] }, v.key)) }),
              /* @__PURE__ */ jsx12("div", { className: "dimo-draw-prompt-preview-box", children: liveFillPreview }),
              /* @__PURE__ */ jsxs12("div", { className: "dimo-draw-modal-actions", children: [
                /* @__PURE__ */ jsx12(
                  "button",
                  {
                    type: "button",
                    onClick: () => setFillTarget(null),
                    className: "dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm",
                    children: "\u53D6\u6D88"
                  }
                ),
                /* @__PURE__ */ jsx12(
                  "button",
                  {
                    type: "button",
                    disabled: saving,
                    onClick: () => void handleConfirmFill(),
                    className: "dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm",
                    children: saving ? "\u521B\u5EFA\u4E2D\u2026" : "\u4EE5\u8BE5\u6A21\u677F\u5F00\u59CB\u7ED8\u753B"
                  }
                )
              ] })
            ]
          }
        )
      }
    ) : null
  ] });
}

// plugins/draw/src/components/DrawRoot.tsx
import { Fragment as Fragment6, jsx as jsx13, jsxs as jsxs13 } from "react/jsx-runtime";
var readFileAsDataUrl2 = (file) => new Promise((resolve, reject) => {
  const reader = new FileReader();
  reader.onload = () => resolve(String(reader.result ?? ""));
  reader.onerror = () => reject(reader.error ?? new Error("Failed to read image file"));
  reader.readAsDataURL(file);
});
var sanitizeFilename = (raw) => (raw || "artwork").replace(/[<>:"/\\|?*\x00-\x1f]/g, "_").replace(/\s+/g, "-").slice(0, 64);
var extensionForMime = (mime) => mime === "image/jpeg" ? "jpg" : mime === "image/webp" ? "webp" : mime === "image/svg+xml" ? "svg" : "png";
async function imageUrlToPngBlob(src) {
  const res = await fetch(src);
  const blob = await res.blob();
  if (blob.type === "image/png") return blob;
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => {
      const canvas = document.createElement("canvas");
      canvas.width = img.naturalWidth || 1024;
      canvas.height = img.naturalHeight || 1024;
      const ctx2d = canvas.getContext("2d");
      if (!ctx2d) {
        reject(new Error("Canvas context unavailable"));
        return;
      }
      ctx2d.drawImage(img, 0, 0);
      canvas.toBlob((out) => out ? resolve(out) : reject(new Error("PNG conversion failed")), "image/png");
    };
    img.onerror = () => reject(new Error("Failed to decode image"));
    img.src = src;
  });
}
async function saveImageUrlAs(src, filename, mimeType) {
  const res = await fetch(src);
  const blob = await res.blob();
  const ext = extensionForMime(mimeType || blob.type);
  const finalName = filename.endsWith(`.${ext}`) ? filename : `${filename}.${ext}`;
  const picker = window.showSaveFilePicker;
  if (typeof picker === "function") {
    const handle = await picker({
      suggestedName: finalName,
      types: [{ description: "Image", accept: { [blob.type || "image/png"]: [`.${ext}`] } }]
    });
    const writable = await handle.createWritable();
    await writable.write(blob);
    await writable.close();
    return;
  }
  const objectUrl = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = objectUrl;
  a.download = finalName;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(objectUrl), 1500);
}
var makeFallbackRecord = () => {
  const now = (/* @__PURE__ */ new Date()).toISOString();
  return {
    id: "rec_local_empty",
    title: "\u65B0\u753B\u5BA4",
    origin: "studio",
    callerConversationId: null,
    createdAt: now,
    updatedAt: now,
    params: { ...DEFAULT_COMPOSER_PARAMS },
    viewport: { x: 0, y: 0, zoom: 1 },
    nodes: [],
    canvasFilter: "all",
    messages: [],
    annotationDraft: null
  };
};
function DrawRoot({ ctx, initialTab = "studio" }) {
  const { t } = useDrawI18n();
  const [activeTab, setActiveTab] = useState13(initialTab);
  const [loading, setLoading] = useState13(true);
  const [busy, setBusy] = useState13(false);
  const [config, setConfig] = useState13(
    () => normalizeDrawConfig(DEFAULT_DRAW_CONFIG)
  );
  const [records, setRecords] = useState13([]);
  const [activeRecordId, setActiveRecordId] = useState13(null);
  const [gallery, setGallery] = useState13([]);
  const [templates, setTemplates] = useState13([]);
  const [skills, setSkills] = useState13([]);
  const [blobUrls, setBlobUrls] = useState13({});
  const [pendingAttachments, setPendingAttachments] = useState13([]);
  const [draftSkillIds, setDraftSkillIds] = useState13([]);
  const [composerText, setComposerText] = useState13("");
  const [generatingInfo, setGeneratingInfo] = useState13(null);
  const [focusImageId, setFocusImageId] = useState13(null);
  const [focusTrigger, setFocusTrigger] = useState13(0);
  const [annotatingImageId, setAnnotatingImageId] = useState13(null);
  const [contextMenu, setContextMenu] = useState13(null);
  const [toast, setToast] = useState13(null);
  const toastTimerRef = useRef7(null);
  const saveTimerRef = useRef7(null);
  const pendingSnapshotRef = useRef7(null);
  const optimisticMessagesRef = useRef7(/* @__PURE__ */ new Map());
  const preserveLocalInFlight = useCallback6((serverRec) => {
    let next = serverRec;
    const pending = pendingSnapshotRef.current;
    if (pending && pending.recordId === serverRec.id) {
      next = {
        ...next,
        ...pending.patch,
        params: pending.patch.params ? { ...next.params, ...pending.patch.params } : next.params,
        viewport: pending.patch.viewport ? { ...next.viewport, ...pending.patch.viewport } : next.viewport
      };
    }
    const inFlight = optimisticMessagesRef.current.get(serverRec.id);
    if (inFlight && inFlight.length > 0) {
      const existingIds = new Set(next.messages.map((m) => m.id));
      const missing = inFlight.filter((m) => !existingIds.has(m.id));
      if (missing.length > 0) {
        next = { ...next, messages: [...next.messages, ...missing] };
      }
    }
    return next;
  }, []);
  const mergeServerRecords = useCallback6(
    (serverList) => {
      setRecords((prev) => {
        const merged = serverList.map((rec) => preserveLocalInFlight(rec));
        const localEmptyMsgs = optimisticMessagesRef.current.get("rec_local_empty");
        if (localEmptyMsgs && localEmptyMsgs.length > 0 && !merged.some((r) => r.id === "rec_local_empty")) {
          const prevLocal = prev.find((r) => r.id === "rec_local_empty") ?? makeFallbackRecord();
          merged.unshift(preserveLocalInFlight(prevLocal));
        }
        return merged;
      });
    },
    [preserveLocalInFlight]
  );
  const mergeSingleServerRecord = useCallback6(
    (serverRec) => {
      const next = preserveLocalInFlight(serverRec);
      setRecords(
        (prev) => prev.some((r) => r.id === next.id) ? prev.map((r) => r.id === next.id ? next : r) : [next, ...prev]
      );
    },
    [preserveLocalInFlight]
  );
  const showToast = useCallback6((text, kind = "info") => {
    setToast({ text, kind });
    if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    toastTimerRef.current = setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 3200);
  }, []);
  const invokeWorker = useCallback6(
    async (handler, input) => ctx.worker.invoke(handler, input ?? {}),
    [ctx]
  );
  const mergeGalleryItems = useCallback6((incoming) => {
    if (!Array.isArray(incoming) || incoming.length === 0) return;
    setGallery((prev) => {
      const byId = /* @__PURE__ */ new Map();
      for (const item of incoming) if (item?.id) byId.set(item.id, item);
      for (const item of prev) if (item?.id && !byId.has(item.id)) byId.set(item.id, item);
      return Array.from(byId.values()).sort((a, b) => (b.createdAt || "").localeCompare(a.createdAt || ""));
    });
    setBlobUrls((prev) => {
      const next = { ...prev };
      let changed = false;
      for (const item of incoming) {
        const url = item.dataUrl || item.thumbDataUrl || item.thumbUrl || item.imageUrl;
        if (item.blobId && url && next[item.blobId] !== url) {
          next[item.blobId] = url;
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, []);
  const loadBootstrap = useCallback6(async () => {
    setLoading(true);
    try {
      const data = await invokeWorker("draw.bootstrap", {}) ?? {};
      if (data.config) setConfig(normalizeDrawConfig(data.config));
      const recs = Array.isArray(data.records) ? data.records : [];
      mergeServerRecords(recs);
      setActiveRecordId((prev) => prev && recs.some((r) => r.id === prev) ? prev : recs[0]?.id ?? null);
      const rawGallery = data.gallery;
      const flatGallery = Array.isArray(rawGallery) ? rawGallery : [
        ...Array.isArray(rawGallery?.outputs) ? rawGallery.outputs : [],
        ...Array.isArray(rawGallery?.assets) ? rawGallery.assets : []
      ];
      setGallery(flatGallery);
      const urlMap = {};
      for (const item of flatGallery) {
        const url = item.dataUrl || item.thumbDataUrl || item.thumbUrl || item.imageUrl;
        if (item.blobId && url) urlMap[item.blobId] = url;
      }
      setBlobUrls(urlMap);
      if (Array.isArray(data.templates)) setTemplates(data.templates);
      if (Array.isArray(data.skills)) setSkills(data.skills);
    } catch (err) {
      showToast(`\u521D\u59CB\u5316\u7ED8\u56FE\u5DE5\u4F5C\u53F0\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
    } finally {
      setLoading(false);
    }
  }, [invokeWorker, mergeServerRecords, showToast]);
  useEffect10(() => {
    void loadBootstrap();
    return () => {
      if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    };
  }, [loadBootstrap]);
  useEffect10(() => {
    if (!contextMenu) return;
    const onDown = () => setContextMenu(null);
    const onKey = (e) => {
      if (e.key === "Escape") setContextMenu(null);
    };
    window.addEventListener("click", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [contextMenu]);
  useEffect10(() => {
    if (activeTab === "records") {
      void invokeWorker("draw.records.list", {}).then((res) => {
        if (Array.isArray(res?.records)) mergeServerRecords(res.records);
      }).catch(() => {
      });
    } else if (activeTab === "gallery") {
      void invokeWorker("draw.gallery.list", {}).then((res) => {
        if (Array.isArray(res?.items)) mergeGalleryItems(res.items);
      }).catch(() => {
      });
    }
  }, [activeTab, invokeWorker, mergeGalleryItems, mergeServerRecords]);
  const flushPendingSnapshot = useCallback6(async () => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const pending = pendingSnapshotRef.current;
    if (!pending) return;
    pendingSnapshotRef.current = null;
    try {
      await invokeWorker("draw.records.saveSnapshot", { recordId: pending.recordId, patch: pending.patch });
    } catch {
    }
  }, [invokeWorker]);
  const scheduleSnapshotSave = useCallback6(
    (recordId, patch) => {
      if (pendingSnapshotRef.current && pendingSnapshotRef.current.recordId !== recordId) {
        void flushPendingSnapshot();
      }
      pendingSnapshotRef.current = {
        recordId,
        patch: { ...pendingSnapshotRef.current?.patch ?? {}, ...patch }
      };
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => void flushPendingSnapshot(), Math.max(500, Number(config.autoSaveSnapshotMs) || 1500));
    },
    [config.autoSaveSnapshotMs, flushPendingSnapshot]
  );
  const imageMap = useMemo9(() => {
    const map = {};
    for (const item of gallery) map[item.id] = item;
    return map;
  }, [gallery]);
  const activeRecord = useMemo9(
    () => (activeRecordId ? records.find((r) => r.id === activeRecordId) : null) ?? records[0] ?? makeFallbackRecord(),
    [records, activeRecordId]
  );
  const resolveImageUrl = useCallback6(
    (itemOrBlobId) => {
      if (typeof itemOrBlobId === "string") {
        const byImg = imageMap[itemOrBlobId];
        return byImg ? byImg.dataUrl || byImg.thumbDataUrl || byImg.thumbUrl || byImg.imageUrl || blobUrls[byImg.blobId] || "" : blobUrls[itemOrBlobId] || "";
      }
      const item = itemOrBlobId;
      return item.dataUrl || item.thumbDataUrl || item.thumbUrl || item.imageUrl || blobUrls[item.blobId] || "";
    },
    [imageMap, blobUrls]
  );
  const upsertRecord = useCallback6((rec) => {
    const next = preserveLocalInFlight(rec);
    setRecords((prev) => {
      const cleaned = prev.filter((r) => r.id !== "rec_local_empty" || r.id === next.id);
      return cleaned.some((r) => r.id === next.id) ? cleaned.map((r) => r.id === next.id ? next : r) : [next, ...cleaned];
    });
    setActiveRecordId(next.id);
  }, [preserveLocalInFlight]);
  const handleCreateRecord = useCallback6(
    async (overrides) => {
      await flushPendingSnapshot();
      try {
        const res = await invokeWorker("draw.records.create", {
          title: overrides?.title || `\u65B0\u753B\u5BA4 ${records.length + 1}`,
          params: overrides?.params ?? {
            ...DEFAULT_COMPOSER_PARAMS,
            profileId: config.defaultGenerateProfileId,
            modelId: config.defaultGenerateModelId
          }
        });
        if (res?.record) {
          setRecords((prev) => [res.record, ...prev]);
          setActiveRecordId(res.record.id);
          setActiveTab("studio");
          setAnnotatingImageId(null);
          setPendingAttachments([]);
          setComposerText("");
          showToast(`\u5DF2\u521B\u5EFA\u753B\u5BA4\u300C${res.record.title}\u300D`);
          return res.record;
        }
      } catch (err) {
        showToast(`\u65B0\u5EFA\u753B\u5BA4\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      }
      return null;
    },
    [config.defaultGenerateModelId, config.defaultGenerateProfileId, flushPendingSnapshot, invokeWorker, records.length, showToast]
  );
  useEffect10(() => {
    if (typeof window === "undefined") return;
    const onCommand = (ev) => {
      const detail = ev.detail;
      if (detail?.type === "open") setActiveTab("studio");
      else if (detail?.type === "new-record") void handleCreateRecord();
    };
    const onConfigUpdated = (ev) => {
      const detail = ev.detail;
      if (detail) setConfig(normalizeDrawConfig(detail));
    };
    const onFocus = () => {
      void invokeWorker("draw.records.list", {}).then((res) => {
        if (Array.isArray(res?.records)) mergeServerRecords(res.records);
      }).catch(() => {
      });
    };
    window.addEventListener("dimo-draw:command", onCommand);
    window.addEventListener("dimo-draw:config-updated", onConfigUpdated);
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("dimo-draw:command", onCommand);
      window.removeEventListener("dimo-draw:config-updated", onConfigUpdated);
      window.removeEventListener("focus", onFocus);
    };
  }, [handleCreateRecord, invokeWorker, mergeServerRecords]);
  const handleOpenRecord = useCallback6(
    async (recordId, focusId) => {
      await flushPendingSnapshot();
      setActiveRecordId(recordId);
      setActiveTab("studio");
      setAnnotatingImageId(null);
      if (focusId) {
        setFocusImageId(focusId);
        setFocusTrigger((n) => n + 1);
      }
      try {
        const res = await invokeWorker("draw.records.get", { recordId });
        if (res?.record) mergeSingleServerRecord(res.record);
        if (res?.imageMap) mergeGalleryItems(Object.values(res.imageMap));
      } catch {
      }
    },
    [flushPendingSnapshot, invokeWorker, mergeGalleryItems, mergeSingleServerRecord]
  );
  const handleRenameRecord = useCallback6(
    async (recordId, title) => {
      const clean = title.trim();
      if (!clean) return;
      setRecords((prev) => prev.map((r) => r.id === recordId ? { ...r, title: clean } : r));
      try {
        const res = await invokeWorker("draw.records.rename", { recordId, title: clean });
        if (res?.record) mergeSingleServerRecord(res.record);
      } catch (err) {
        showToast(`\u91CD\u547D\u540D\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      }
    },
    [invokeWorker, mergeSingleServerRecord, showToast]
  );
  const handleDeleteRecord = useCallback6(
    async (recordId) => {
      try {
        await invokeWorker("draw.records.delete", { recordId });
        setRecords((prev) => {
          const next = prev.filter((r) => r.id !== recordId);
          if (activeRecordId === recordId) setActiveRecordId(next[0]?.id ?? null);
          return next;
        });
        showToast("\u5DF2\u5220\u9664\u7ED8\u753B\u8BB0\u5F55");
      } catch (err) {
        showToast(`\u5220\u9664\u8BB0\u5F55\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      }
    },
    [activeRecordId, invokeWorker, showToast]
  );
  const handleSnapshotChange = useCallback6(
    (patch) => {
      const targetId = activeRecord.id;
      if (!targetId || targetId === "rec_local_empty") return;
      setRecords((prev) => prev.map((r) => r.id !== targetId ? r : {
        ...r,
        ...patch,
        params: patch.params ? { ...r.params, ...patch.params } : r.params,
        viewport: patch.viewport ? { ...r.viewport, ...patch.viewport } : r.viewport,
        updatedAt: (/* @__PURE__ */ new Date()).toISOString()
      }));
      scheduleSnapshotSave(targetId, patch);
    },
    [activeRecord.id, scheduleSnapshotSave]
  );
  const handleUpdateParams = useCallback6(
    (patch) => handleSnapshotChange({ params: { ...activeRecord.params, ...patch } }),
    [activeRecord.params, handleSnapshotChange]
  );
  const handleSwitchProvider = useCallback6(
    async (nextProfileId) => {
      const targetProfile = config.providerProfiles.find((p) => p.id === nextProfileId && p.enabled !== false);
      if (!targetProfile) return;
      const targetModel = targetProfile.models.find((m) => m.enabled !== false) ?? targetProfile.models[0] ?? null;
      const nextParams = {
        ...activeRecord.params,
        profileId: targetProfile.id,
        modelId: targetModel?.id ?? ""
      };
      if (targetModel?.capabilities) {
        const caps = targetModel.capabilities;
        if (caps.supportedRatios.length > 0 && !caps.supportedRatios.includes(nextParams.ratio)) {
          nextParams.ratio = caps.supportedRatios[0];
        }
        if (caps.supportedResolutions.length > 0 && !caps.supportedResolutions.includes(nextParams.resolution)) {
          nextParams.resolution = caps.supportedResolutions[0];
        }
        if (!caps.transparentBg && nextParams.transparentBg) nextParams.transparentBg = false;
        if (!caps.supportsSeed && nextParams.lockSeed) {
          nextParams.lockSeed = false;
          nextParams.seed = null;
        }
      }
      const noticeMsg = {
        id: `sys_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
        role: "system",
        kind: "context-reset",
        createdAt: (/* @__PURE__ */ new Date()).toISOString(),
        text: t("switchedContextNotice", { name: targetProfile.name })
      };
      const nextMessages = [...activeRecord.messages, noticeMsg];
      setDraftSkillIds([]);
      setRecords(
        (prev) => prev.map(
          (r) => r.id !== activeRecord.id ? r : {
            ...r,
            params: nextParams,
            messages: nextMessages,
            updatedAt: noticeMsg.createdAt
          }
        )
      );
      if (activeRecord.id && activeRecord.id !== "rec_local_empty") {
        await flushPendingSnapshot();
        try {
          await invokeWorker("draw.records.saveSnapshot", {
            recordId: activeRecord.id,
            patch: { params: nextParams, messages: nextMessages }
          });
        } catch {
        }
      }
    },
    [activeRecord.id, activeRecord.messages, activeRecord.params, config.providerProfiles, flushPendingSnapshot, invokeWorker, t]
  );
  const handleUploadAsset = useCallback6(async (file) => {
    const dataUrl = await readFileAsDataUrl2(file);
    const title = file.name.replace(/\.[^.]+$/, "") || "\u5BFC\u5165\u7D20\u6750";
    const res = await invokeWorker("draw.gallery.addAsset", {
      dataUrl,
      mimeType: file.type || "image/png",
      title,
      tags: ["\u672C\u5730\u5BFC\u5165"]
    });
    if (res?.item) {
      mergeGalleryItems([res.item]);
      showToast(`\u5DF2\u5BFC\u5165\u7D20\u6750\u300C${res.item.title}\u300D`);
    }
  }, [invokeWorker, mergeGalleryItems, showToast]);
  const handleToggleStar = useCallback6(async (imageId) => {
    try {
      const res = await invokeWorker("draw.gallery.toggleStar", { imageId });
      if (res?.item) mergeGalleryItems([res.item]);
    } catch (err) {
      showToast(`\u6536\u85CF\u64CD\u4F5C\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
    }
  }, [invokeWorker, mergeGalleryItems, showToast]);
  const handleDeleteGalleryItem = useCallback6(async (imageId) => {
    try {
      await invokeWorker("draw.gallery.delete", { id: imageId });
      setGallery((prev) => prev.filter((g) => g.id !== imageId));
      showToast("\u5DF2\u5220\u9664\u56FE\u7247");
    } catch (err) {
      showToast(`\u5220\u9664\u56FE\u7247\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
    }
  }, [invokeWorker, showToast]);
  const handleExportImages = useCallback6(async (imageIds) => {
    if (imageIds.length === 0) return;
    const baseDir = (config.defaultExportDir || "assets/images").replace(/[\\/]+$/, "");
    const exported = [];
    for (const id of imageIds) {
      const item = imageMap[id];
      if (!item) continue;
      const destPath = `${baseDir}/${sanitizeFilename(item.title)}-${item.id.slice(-6)}.${extensionForMime(item.mimeType)}`;
      try {
        const res = await invokeWorker("draw.gallery.export", { imageId: id, destPath });
        if (res?.exportedPath) exported.push(res.exportedPath);
      } catch (err) {
        showToast(`\u5BFC\u51FA\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      }
    }
    if (exported.length === 1) showToast(`\u5DF2\u5BFC\u51FA\u81F3 ${exported[0]}`);
    else if (exported.length > 1) showToast(`\u5DF2\u5BFC\u51FA ${exported.length} \u5F20\u56FE\u50CF\u81F3 ${baseDir}/`);
  }, [config.defaultExportDir, imageMap, invokeWorker, showToast]);
  const handleSend = useCallback6(
    async ({ text, batchLines }) => {
      const trimmed = text.trim();
      const validBatch = (batchLines ?? []).map((l) => l.trim()).filter(Boolean);
      if (!trimmed && validBatch.length === 0) return;
      await flushPendingSnapshot();
      const targetRecordId = activeRecord.id;
      const recordId = targetRecordId !== "rec_local_empty" ? targetRecordId : void 0;
      const snapshotAttachments = [...pendingAttachments];
      const snapshotDraftSkillIds = [...draftSkillIds];
      const wireAttachments = snapshotAttachments.map(({ kind, imageId, blobId, dataUrl, mimeType, label }) => ({
        kind,
        imageId,
        blobId,
        dataUrl,
        mimeType,
        label
      }));
      const inlineTokenNames = extractSkillTokens(trimmed);
      const resolvedInlineIds = inlineTokenNames.map((name) => skills.find((s) => s.name === name || s.id === name)?.id).filter((id) => Boolean(id));
      const effectiveSkillIds = Array.from(/* @__PURE__ */ new Set([...snapshotDraftSkillIds, ...resolvedInlineIds]));
      const annoAtt = snapshotAttachments.find((a) => a.kind === "annotation" || a.annotations && a.annotations.length > 0);
      const mode = annoAtt ? "inpaint" : snapshotAttachments.length > 0 ? "edit" : "generate";
      const optimisticUserMsgId = `opt_user_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
      const optimisticText = validBatch.length > 0 ? `\u6279\u91CF\u4EFB\u52A1\uFF08${validBatch.length} \u9879\uFF09
${validBatch.slice(0, 6).map((l, i) => `${i + 1}. ${l.slice(0, 48)}`).join("\n")}${validBatch.length > 6 ? `
\u2026 \u5171 ${validBatch.length} \u9879` : ""}` : trimmed;
      const optimisticUserMsg = {
        id: optimisticUserMsgId,
        role: "user",
        createdAt: (/* @__PURE__ */ new Date()).toISOString(),
        text: optimisticText,
        ...effectiveSkillIds.length > 0 ? { skillIds: effectiveSkillIds } : {},
        ...snapshotAttachments.length > 0 ? {
          attachments: snapshotAttachments.map((att) => ({
            kind: att.kind,
            imageId: att.imageId,
            blobId: att.blobId || "",
            label: att.label,
            previewUrl: att.annotatedPreviewDataUrl || att.previewUrl || att.dataUrl || "",
            annotations: att.annotations
          }))
        } : {}
      };
      const statusLabel = validBatch.length > 0 ? `\u6279\u91CF\u751F\u6210\u4E2D\uFF08${validBatch.length} \u9879\uFF09\u2026` : mode === "inpaint" ? "\u5C40\u90E8\u91CD\u7ED8\u4E2D\u2026" : mode === "edit" ? "\u6539\u56FE\u751F\u6210\u4E2D\u2026" : "\u6B63\u5728\u751F\u6210\u56FE\u50CF\u2026";
      const clearOptimistic = () => {
        const existing = optimisticMessagesRef.current.get(targetRecordId);
        if (!existing) return;
        const remaining = existing.filter((m) => m.id !== optimisticUserMsgId);
        if (remaining.length > 0) optimisticMessagesRef.current.set(targetRecordId, remaining);
        else optimisticMessagesRef.current.delete(targetRecordId);
      };
      const currentInFlight = optimisticMessagesRef.current.get(targetRecordId) ?? [];
      optimisticMessagesRef.current.set(targetRecordId, [...currentInFlight, optimisticUserMsg]);
      setComposerText("");
      setDraftSkillIds([]);
      setPendingAttachments([]);
      setRecords((prev) => {
        if (prev.some((r) => r.id === targetRecordId)) {
          return prev.map(
            (r) => r.id !== targetRecordId ? r : { ...r, messages: [...r.messages, optimisticUserMsg] }
          );
        }
        return [{ ...activeRecord, messages: [...activeRecord.messages, optimisticUserMsg] }, ...prev];
      });
      setBusy(true);
      setGeneratingInfo({ recordId: targetRecordId, startedAt: Date.now(), label: statusLabel });
      try {
        if (validBatch.length > 0) {
          const res2 = await invokeWorker("draw.batch", {
            recordId,
            items: validBatch.map((prompt) => ({ prompt, attachments: wireAttachments, skillIds: effectiveSkillIds })),
            params: activeRecord.params,
            mode: snapshotAttachments.length > 0 ? "edit" : "generate"
          });
          clearOptimistic();
          if (res2?.record) upsertRecord(res2.record);
          if (res2?.imageMap) mergeGalleryItems(Object.values(res2.imageMap));
          if (res2?.newImages?.length) {
            mergeGalleryItems(res2.newImages);
            setFocusImageId(res2.newImages[0].id);
            setFocusTrigger((n) => n + 1);
          }
          showToast(`\u6279\u91CF\u4EFB\u52A1\u5B8C\u6210\uFF1A${res2?.completed ?? 0}/${res2?.total ?? validBatch.length} \u6210\u529F`);
          return;
        }
        const res = await invokeWorker("draw.generate", {
          recordId,
          prompt: trimmed,
          params: activeRecord.params,
          attachments: wireAttachments,
          skillIds: effectiveSkillIds,
          mode,
          annotations: annoAtt?.annotations ?? [],
          maskDataUrl: annoAtt?.maskDataUrl,
          annotatedPreviewDataUrl: annoAtt?.annotatedPreviewDataUrl,
          parentImageId: annoAtt?.imageId ?? snapshotAttachments[0]?.imageId
        });
        clearOptimistic();
        if (res?.record) upsertRecord(res.record);
        if (res?.imageMap) mergeGalleryItems(Object.values(res.imageMap));
        if (res?.newImages?.length) {
          mergeGalleryItems(res.newImages);
          setFocusImageId(res.newImages[0].id);
          setFocusTrigger((n) => n + 1);
        }
      } catch (err) {
        clearOptimistic();
        const msg = err instanceof Error ? err.message : String(err);
        setRecords(
          (prev) => prev.map(
            (r) => r.id !== targetRecordId ? r : { ...r, messages: r.messages.filter((m) => m.id !== optimisticUserMsgId) }
          ).filter((r) => !(r.id === "rec_local_empty" && r.messages.length === 0))
        );
        setComposerText((curr) => curr ? curr : trimmed);
        setPendingAttachments((curr) => curr.length > 0 ? curr : snapshotAttachments);
        setDraftSkillIds((curr) => curr.length > 0 ? curr : snapshotDraftSkillIds);
        showToast(msg, "error");
        if (msg.includes("\u7ED8\u56FE\u5DE5\u574A") || msg.includes("\u6A21\u578B API") || msg.includes("\u670D\u52A1\u5546")) setActiveTab("settings");
      } finally {
        clearOptimistic();
        setBusy(false);
        setGeneratingInfo(null);
      }
    },
    [activeRecord, draftSkillIds, flushPendingSnapshot, invokeWorker, mergeGalleryItems, pendingAttachments, showToast, skills, upsertRecord]
  );
  const handleSendAnnotations = useCallback6(
    (payload) => {
      const att = {
        id: `anno_${Date.now().toString(36)}`,
        kind: "annotation",
        imageId: payload.sourceImageId,
        label: `${payload.sourceTitle} \xB7 ${payload.annotations.length} \u5904\u6807\u6CE8`,
        previewUrl: payload.annotatedPreviewDataUrl,
        maskDataUrl: payload.maskDataUrl,
        annotatedPreviewDataUrl: payload.annotatedPreviewDataUrl,
        annotations: payload.annotations
      };
      setPendingAttachments((prev) => [...prev.filter((p) => p.kind !== "annotation"), att]);
      setAnnotatingImageId(null);
      if (!composerText.trim()) {
        const summary = payload.annotations.map((a) => `#${a.index} ${a.note}`.trim()).filter(Boolean).join("\uFF1B");
        if (summary) setComposerText(`\u6309\u6807\u6CE8\u4FEE\u6539\uFF1A${summary}`);
      }
      showToast(`\u5DF2\u5C06 ${payload.annotations.length} \u5904\u6807\u6CE8\u88C5\u5165\u9644\u4EF6 Drawer`);
    },
    [composerText, showToast]
  );
  const handleBatchCanvasAction = useCallback6(
    async (action, imageIds) => {
      if (imageIds.length === 0) return;
      if (action === "delete") {
        const removeSet = new Set(imageIds);
        const nextNodes = activeRecord.nodes.filter((n) => !removeSet.has(n.imageId));
        const removedCount = activeRecord.nodes.length - nextNodes.length;
        if (removedCount <= 0) return;
        if (annotatingImageId && removeSet.has(annotatingImageId)) {
          setAnnotatingImageId(null);
        }
        handleSnapshotChange({ nodes: nextNodes });
        await flushPendingSnapshot();
        showToast(removedCount === 1 ? "\u5DF2\u4ECE\u753B\u5E03\u5220\u9664\u8BE5\u56FE\u7247" : `\u5DF2\u4ECE\u753B\u5E03\u5220\u9664 ${removedCount} \u5F20\u56FE\u7247`);
        return;
      }
      if (action === "export") {
        await handleExportImages(imageIds);
        return;
      }
      if (action === "batch-edit") {
        const additions = imageIds.map((id) => imageMap[id]).filter((item) => Boolean(item)).map((item) => ({
          id: `batchref_${item.id}`,
          kind: "batch-ref",
          imageId: item.id,
          blobId: item.blobId,
          label: item.title,
          previewUrl: resolveImageUrl(item)
        }));
        setPendingAttachments((prev) => {
          const existing = new Set(prev.map((p) => p.imageId));
          return [...prev, ...additions.filter((a) => !existing.has(a.imageId))];
        });
        showToast(`\u5DF2\u5C06 ${additions.length} \u5F20\u753B\u5E03\u56FE\u50CF\u88C5\u5165\u9644\u4EF6 Drawer`);
        return;
      }
      setBusy(true);
      try {
        const res = await invokeWorker("draw.batch", {
          recordId: activeRecord.id !== "rec_local_empty" ? activeRecord.id : void 0,
          mode: "upscale",
          params: {
            ...activeRecord.params,
            resolution: "4K",
            profileId: config.defaultUpscaleProfileId || activeRecord.params.profileId,
            modelId: config.defaultUpscaleModelId || activeRecord.params.modelId
          },
          items: imageIds.map((id) => ({ prompt: "4K \u9AD8\u6E05\u653E\u5927\uFF0C\u4FDD\u7559\u539F\u56FE\u6784\u56FE\u3001\u4E3B\u4F53\u4E0E\u7EC6\u8282\u4E00\u81F4\u6027", attachments: [{ imageId: id }] }))
        });
        if (res?.record) upsertRecord(res.record);
        if (res?.imageMap) mergeGalleryItems(Object.values(res.imageMap));
        if (res?.newImages) mergeGalleryItems(res.newImages);
        showToast(`\u5DF2\u5B8C\u6210 ${imageIds.length} \u5F20\u56FE\u50CF 4K \u653E\u5927`);
      } catch (err) {
        showToast(`4K \u653E\u5927\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      } finally {
        setBusy(false);
      }
    },
    [activeRecord.id, activeRecord.nodes, activeRecord.params, annotatingImageId, config.defaultUpscaleModelId, config.defaultUpscaleProfileId, flushPendingSnapshot, handleExportImages, handleSnapshotChange, imageMap, invokeWorker, mergeGalleryItems, resolveImageUrl, showToast, upsertRecord]
  );
  const handleReferenceAsset = useCallback6(
    (item) => {
      const att = {
        id: `asset_${item.id}`,
        kind: "asset",
        imageId: item.id,
        blobId: item.blobId,
        label: item.title,
        previewUrl: resolveImageUrl(item)
      };
      setPendingAttachments((prev) => prev.some((p) => p.imageId === item.id) ? prev : [...prev, att]);
      setActiveTab("studio");
      showToast(`\u5DF2\u5F15\u7528\u7D20\u6750\u300C${item.title}\u300D\u5230\u9644\u4EF6 Drawer`);
    },
    [resolveImageUrl, showToast]
  );
  const handleOpenContextMenu = useCallback6(
    (e, imageId, opts) => {
      e.preventDefault();
      e.stopPropagation();
      const x = Math.min(e.clientX, Math.max(8, window.innerWidth - 224));
      const y = Math.min(e.clientY, Math.max(8, window.innerHeight - 320));
      setContextMenu({
        x,
        y,
        imageId,
        source: opts?.source,
        selectedIds: opts?.selectedIds
      });
    },
    []
  );
  const handleCtxAction = async (kind) => {
    if (!contextMenu) return;
    const { imageId, selectedIds: ctxSelectedIds } = contextMenu;
    const item = imageMap[imageId];
    setContextMenu(null);
    if (kind === "delete-canvas") {
      const targetIds = ctxSelectedIds && ctxSelectedIds.length > 0 ? ctxSelectedIds : [imageId];
      await handleBatchCanvasAction("delete", targetIds);
      return;
    }
    if (!item) return;
    if (kind === "copy") {
      const src = resolveImageUrl(item);
      if (!src) {
        showToast("\u56FE\u7247\u5C1A\u672A\u52A0\u8F7D\uFF0C\u65E0\u6CD5\u590D\u5236", "error");
        return;
      }
      try {
        const pngBlob = await imageUrlToPngBlob(src);
        await navigator.clipboard.write([new ClipboardItem({ "image/png": pngBlob })]);
        showToast("\u5DF2\u590D\u5236\u56FE\u7247\u5230\u526A\u8D34\u677F");
      } catch (err) {
        showToast(`\u590D\u5236\u56FE\u7247\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      }
    } else if (kind === "save-as") {
      const src = resolveImageUrl(item);
      if (!src) {
        showToast("\u56FE\u7247\u5C1A\u672A\u52A0\u8F7D\uFF0C\u65E0\u6CD5\u53E6\u5B58\u4E3A", "error");
        return;
      }
      try {
        const baseName = `${sanitizeFilename(item.title)}-${item.id.slice(-6)}`;
        await saveImageUrlAs(src, baseName, item.mimeType);
        showToast("\u56FE\u7247\u5DF2\u53E6\u5B58\u4E3A");
      } catch (err) {
        if (err instanceof DOMException && err.name === "AbortError") return;
        showToast(`\u53E6\u5B58\u4E3A\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      }
    } else if (kind === "record") {
      void handleOpenRecord(item.provenance?.recordId || activeRecord.id, item.id);
      showToast("\u5DF2\u8FD8\u539F\u6240\u5C5E\u7ED8\u753B\u8BB0\u5F55\u5E76\u5B9A\u4F4D\u753B\u5E03\u56FE\u50CF");
    } else if (kind === "annotate") {
      setActiveRecordId(item.provenance?.recordId || activeRecord.id);
      setActiveTab("studio");
      setAnnotatingImageId(item.id);
    } else if (kind === "reference") {
      handleReferenceAsset(item);
    } else if (kind === "promote") {
      try {
        const res = await invokeWorker("draw.gallery.promote", { outputId: imageId });
        if (res?.item) {
          mergeGalleryItems([res.item]);
          showToast(`\u5DF2\u8F6C\u5B58\u300C${res.item.title}\u300D\u81F3\u7D20\u6750\u5E93`);
        }
      } catch (err) {
        showToast(`\u8F6C\u5B58\u7D20\u6750\u5931\u8D25\uFF1A${err instanceof Error ? err.message : String(err)}`, "error");
      }
    } else if (kind === "reuse") {
      const prov = item.provenance;
      if (!prov) {
        showToast("\u8BE5\u56FE\u50CF\u65E0\u5173\u8054\u63D0\u793A\u8BCD\u5143\u6570\u636E");
        return;
      }
      const skillTokens = Array.isArray(prov.skillIds) ? prov.skillIds.map((sid) => skills.find((s) => s.id === sid)?.name).filter((name) => Boolean(name)).filter((name) => !(prov.prompt || "").includes(`$${name}`)).map((name) => `$${name}`).join(" ") : "";
      setComposerText([skillTokens, prov.prompt || ""].filter(Boolean).join(" "));
      setDraftSkillIds([]);
      handleUpdateParams({
        profileId: prov.profileId || activeRecord.params.profileId,
        modelId: prov.modelId || activeRecord.params.modelId,
        ratio: item.ratio || activeRecord.params.ratio,
        resolution: prov.resolution || activeRecord.params.resolution,
        seed: prov.seed ?? null
      });
      setActiveTab("studio");
      showToast("\u5DF2\u590D\u7528\u63D0\u793A\u8BCD\u3001\u6280\u80FD\u4E0E\u751F\u56FE\u53C2\u6570");
    } else if (kind === "export") {
      void handleExportImages([imageId]);
    }
  };
  const navItems = [
    { id: "studio", label: t("navStudio"), icon: /* @__PURE__ */ jsx13(StudioIcon, { size: 17, strokeWidth: 1.7 }) },
    { id: "records", label: `${t("navRecords")} (${records.length})`, icon: /* @__PURE__ */ jsx13(HistoryIcon, { size: 17, strokeWidth: 1.7 }) },
    { id: "gallery", label: `${t("navGallery")} (${gallery.length})`, icon: /* @__PURE__ */ jsx13(GalleryIcon, { size: 17, strokeWidth: 1.7 }) },
    { id: "templates", label: `${t("navTemplates")} (${templates.length})`, icon: /* @__PURE__ */ jsx13(TemplatesIcon, { size: 17, strokeWidth: 1.7 }) },
    { id: "skills", label: `${t("navSkills")} (${skills.length})`, icon: /* @__PURE__ */ jsx13(SparklesIcon, { size: 17, strokeWidth: 1.7 }) }
  ];
  return /* @__PURE__ */ jsxs13("div", { className: "dimo-draw-root", style: { width: "100%", height: "100%", minHeight: 0, display: "flex", flexDirection: "row", position: "relative", overflow: "hidden" }, children: [
    /* @__PURE__ */ jsx13("aside", { className: "dimo-draw-rail dimo-draw-rail-floating", "aria-label": t("appName"), children: /* @__PURE__ */ jsxs13("div", { className: "dimo-draw-rail-pill", children: [
      navItems.map((item) => {
        const active = activeTab === item.id;
        return /* @__PURE__ */ jsx13(
          "button",
          {
            type: "button",
            className: `dimo-draw-rail-btn ${active ? "active" : ""}`,
            title: item.label,
            "aria-label": item.label,
            "aria-current": active ? "page" : void 0,
            onClick: () => setActiveTab(item.id),
            children: item.icon
          },
          item.id
        );
      }),
      /* @__PURE__ */ jsx13(
        "button",
        {
          type: "button",
          className: `dimo-draw-rail-btn ${activeTab === "settings" ? "active" : ""}`,
          title: t("navSettings"),
          "aria-label": t("navSettings"),
          "aria-current": activeTab === "settings" ? "page" : void 0,
          onClick: () => setActiveTab((prev) => prev === "settings" ? "studio" : "settings"),
          children: /* @__PURE__ */ jsx13(SettingsIcon, { size: 17, strokeWidth: 1.7 })
        }
      )
    ] }) }),
    /* @__PURE__ */ jsx13(
      "div",
      {
        className: `dimo-draw-main ${activeTab !== "studio" ? "dimo-draw-main--with-rail-offset" : ""}`,
        style: { flex: 1, minWidth: 0, minHeight: 0, display: "flex", overflow: "hidden", position: "relative" },
        children: loading ? /* @__PURE__ */ jsxs13("div", { style: { flex: 1, display: "flex", alignItems: "center", justifyContent: "center", fontSize: "12px", color: "var(--draw-text-muted, var(--muted-foreground))" }, children: [
          "\u6B63\u5728\u52A0\u8F7D",
          t("appName"),
          "\u2026"
        ] }) : activeTab === "studio" ? /* @__PURE__ */ jsx13(
          StudioView,
          {
            record: activeRecord,
            config,
            gallery,
            skills,
            pendingAttachments,
            draftSkillIds,
            composerText,
            isGenerating: busy,
            generatingInfo: generatingInfo && generatingInfo.recordId === activeRecord.id ? generatingInfo : null,
            focusImageId,
            focusTrigger,
            annotatingImageId,
            resolveImageUrl,
            onRenameRecord: (title) => void handleRenameRecord(activeRecord.id, title),
            onCreateRecord: () => void handleCreateRecord(),
            onOpenRecords: () => setActiveTab("records"),
            onOpenSkills: () => setActiveTab("skills"),
            onOpenSettings: () => setActiveTab("settings"),
            onUpdateParams: handleUpdateParams,
            onSwitchProvider: (pid) => void handleSwitchProvider(pid),
            onSnapshotChange: handleSnapshotChange,
            onComposerTextChange: setComposerText,
            onToggleDraftSkill: (sid) => setDraftSkillIds((prev) => prev.includes(sid) ? prev.filter((id) => id !== sid) : [...prev, sid]),
            onAddAttachment: (att) => setPendingAttachments((prev) => [...prev, att]),
            onRemoveAttachment: (id) => setPendingAttachments((prev) => prev.filter((p) => p.id !== id)),
            onClearAttachments: () => setPendingAttachments([]),
            onSend: (payload) => void handleSend(payload),
            onOpenAnnotator: setAnnotatingImageId,
            onSendAnnotations: handleSendAnnotations,
            onToggleStar: (id) => void handleToggleStar(id),
            onOpenContextMenu: handleOpenContextMenu,
            onReuseMessageParams: (params) => {
              handleUpdateParams(params);
              showToast("\u5DF2\u590D\u7528\u8BE5\u8F6E\u751F\u56FE\u53C2\u6570");
            },
            onBatchCanvasAction: (action, imageIds) => void handleBatchCanvasAction(action, imageIds)
          }
        ) : activeTab === "records" ? /* @__PURE__ */ jsx13(
          RecordsView,
          {
            records,
            activeRecordId: activeRecord.id,
            imageMap,
            onOpenRecord: (id) => void handleOpenRecord(id),
            onCreateRecord: () => void handleCreateRecord(),
            onRenameRecord: handleRenameRecord,
            onDeleteRecord: handleDeleteRecord
          }
        ) : activeTab === "gallery" ? /* @__PURE__ */ jsx13(
          GalleryView,
          {
            items: gallery,
            records,
            onUploadAsset: handleUploadAsset,
            onToggleStar: handleToggleStar,
            onReferenceAsset: handleReferenceAsset,
            onOpenContextMenu: handleOpenContextMenu,
            onOpenRecordForImage: (id) => {
              const item = imageMap[id];
              if (item?.provenance?.recordId) void handleOpenRecord(item.provenance.recordId, id);
            },
            onDeleteItem: handleDeleteGalleryItem
          }
        ) : activeTab === "templates" ? /* @__PURE__ */ jsx13(
          TemplatesView,
          {
            templates,
            skills,
            activeRecord,
            imageMap,
            onNotify: (msg) => showToast(msg),
            onUseTemplate: async ({ template, prompt }) => {
              const tplParams = {
                ...DEFAULT_COMPOSER_PARAMS,
                ...template.defaultParams ?? {},
                profileId: template.defaultParams?.profileId || config.defaultGenerateProfileId,
                modelId: template.defaultParams?.modelId || config.defaultGenerateModelId
              };
              const created = await handleCreateRecord({
                title: template.name,
                params: tplParams
              });
              if (created) {
                const tplSkillTokens = Array.isArray(template.skillIds) ? template.skillIds.map((sid) => skills.find((s) => s.id === sid)?.name).filter((name) => Boolean(name)).filter((name) => !prompt.includes(`$${name}`)).map((name) => `$${name}`).join(" ") : "";
                setDraftSkillIds([]);
                setComposerText([tplSkillTokens, prompt].filter(Boolean).join(" "));
                showToast(`\u5DF2\u57FA\u4E8E\u6A21\u677F\u300C${template.name}\u300D\u521B\u5EFA\u65B0\u753B\u5BA4`);
              }
            },
            onSaveTemplate: async (tpl) => {
              const res = await invokeWorker("draw.templates.save", { template: tpl });
              if (res?.template) {
                setTemplates((prev) => [res.template, ...prev.filter((t2) => t2.id !== res.template.id)]);
                showToast(`\u5DF2\u4FDD\u5B58\u6A21\u677F\u300C${res.template.name}\u300D`);
              }
            },
            onDeleteTemplate: async (id) => {
              await invokeWorker("draw.templates.delete", { id });
              setTemplates((prev) => prev.filter((t2) => t2.id !== id));
              showToast("\u5DF2\u5220\u9664\u6A21\u677F");
            }
          }
        ) : activeTab === "skills" ? /* @__PURE__ */ jsx13(
          SkillsView,
          {
            skills,
            activeDraftSkillIds: draftSkillIds,
            invoke: invokeWorker,
            onSkillUpdated: (updated) => {
              setSkills((prev) => [updated, ...prev.filter((s) => s.id !== updated.id)]);
            },
            onNotify: showToast,
            onSaveSkill: async (skill) => {
              const res = await invokeWorker("draw.skills.save", { skill });
              if (res?.skill) {
                setSkills((prev) => [res.skill, ...prev.filter((s) => s.id !== res.skill.id)]);
                showToast(`\u5DF2\u4FDD\u5B58\u79C1\u57DF\u6280\u80FD\u300C$${res.skill.name}\u300D`);
              }
            },
            onDeleteSkill: async (id) => {
              await invokeWorker("draw.skills.delete", { id });
              setSkills((prev) => prev.filter((s) => s.id !== id));
              setDraftSkillIds((prev) => prev.filter((x) => x !== id));
              showToast("\u5DF2\u5220\u9664\u79C1\u57DF\u7ED8\u56FE\u6280\u80FD");
            },
            onInsertSkillToSession: (skill) => {
              const token = `$${skill.name}`;
              setComposerText((prev) => prev.includes(token) ? prev : `${prev ? `${prev.trimEnd()} ` : ""}${token} `);
              setActiveTab("studio");
              showToast(`\u5DF2\u63D2\u5165 $${skill.name} \u5230\u5F53\u524D\u4F1A\u8BDD`);
            }
          }
        ) : /* @__PURE__ */ jsx13(
          SettingsPage,
          {
            invoke: invokeWorker,
            embedded: true,
            onSaved: (savedConfig) => {
              setConfig(savedConfig);
              showToast("\u7ED8\u56FE\u5DE5\u574A\u8BBE\u7F6E\u5DF2\u66F4\u65B0");
            }
          }
        )
      }
    ),
    contextMenu && imageMap[contextMenu.imageId] ? (() => {
      const ctxItem = imageMap[contextMenu.imageId];
      const isOutput = ctxItem.kind === "output";
      return /* @__PURE__ */ jsxs13(
        "div",
        {
          role: "menu",
          className: "dimo-draw-ctx-menu",
          onClick: (e) => e.stopPropagation(),
          style: { top: `${contextMenu.y}px`, left: `${contextMenu.x}px` },
          children: [
            /* @__PURE__ */ jsxs13("button", { type: "button", role: "menuitem", onClick: () => void handleCtxAction("copy"), className: "dimo-draw-ctx-item", children: [
              /* @__PURE__ */ jsx13(CopyIcon, { size: 13 }),
              "\u590D\u5236\u56FE\u7247"
            ] }),
            /* @__PURE__ */ jsxs13("button", { type: "button", role: "menuitem", onClick: () => void handleCtxAction("save-as"), className: "dimo-draw-ctx-item", children: [
              /* @__PURE__ */ jsx13(DownloadIcon, { size: 13 }),
              "\u53E6\u5B58\u4E3A\u2026"
            ] }),
            isOutput ? /* @__PURE__ */ jsxs13("button", { type: "button", role: "menuitem", onClick: () => void handleCtxAction("record"), className: "dimo-draw-ctx-item", children: [
              /* @__PURE__ */ jsx13(HistoryIcon, { size: 13 }),
              "\u6253\u5F00\u7ED8\u753B\u8BB0\u5F55"
            ] }) : null,
            /* @__PURE__ */ jsx13("div", { className: "dimo-draw-ctx-sep" }),
            isOutput ? /* @__PURE__ */ jsxs13(Fragment6, { children: [
              /* @__PURE__ */ jsxs13("button", { type: "button", role: "menuitem", onClick: () => void handleCtxAction("annotate"), className: "dimo-draw-ctx-item", children: [
                /* @__PURE__ */ jsx13(AnnotateIcon, { size: 13 }),
                "\u8FDB\u5165\u6807\u6CE8\u4FEE\u6539"
              ] }),
              /* @__PURE__ */ jsxs13("button", { type: "button", role: "menuitem", onClick: () => void handleCtxAction("promote"), className: "dimo-draw-ctx-item", children: [
                /* @__PURE__ */ jsx13(PlusIcon, { size: 13 }),
                "\u8F6C\u5B58\u4E3A\u7D20\u6750\u53C2\u8003"
              ] })
            ] }) : /* @__PURE__ */ jsxs13("button", { type: "button", role: "menuitem", onClick: () => void handleCtxAction("reference"), className: "dimo-draw-ctx-item", children: [
              /* @__PURE__ */ jsx13(PlusIcon, { size: 13 }),
              "\u5F15\u7528\u5230\u5F53\u524D\u753B\u5BA4"
            ] }),
            /* @__PURE__ */ jsxs13("button", { type: "button", role: "menuitem", onClick: () => void handleCtxAction("export"), className: "dimo-draw-ctx-item", children: [
              /* @__PURE__ */ jsx13(ExternalIcon, { size: 13 }),
              "\u5BFC\u51FA\u5230\u9879\u76EE\u76EE\u5F55"
            ] }),
            contextMenu.source === "canvas" ? (() => {
              const delCount = contextMenu.selectedIds && contextMenu.selectedIds.length > 1 ? contextMenu.selectedIds.length : 1;
              return /* @__PURE__ */ jsxs13(Fragment6, { children: [
                /* @__PURE__ */ jsx13("div", { className: "dimo-draw-ctx-sep" }),
                /* @__PURE__ */ jsxs13(
                  "button",
                  {
                    type: "button",
                    role: "menuitem",
                    onClick: () => void handleCtxAction("delete-canvas"),
                    className: "dimo-draw-ctx-item dimo-draw-ctx-item-danger",
                    children: [
                      /* @__PURE__ */ jsx13(TrashIcon, { size: 13 }),
                      delCount > 1 ? `\u4ECE\u753B\u5E03\u5220\u9664 (${delCount} \u5F20)` : "\u4ECE\u753B\u5E03\u5220\u9664"
                    ]
                  }
                )
              ] });
            })() : null
          ]
        }
      );
    })() : null,
    toast ? /* @__PURE__ */ jsx13(
      "div",
      {
        role: "status",
        style: {
          position: "absolute",
          bottom: "18px",
          right: "18px",
          maxWidth: "380px",
          padding: "9px 13px",
          borderRadius: "10px",
          background: "var(--draw-surface-popover, var(--popover, #ffffff))",
          border: toast.kind === "error" ? "1px solid rgba(245,24,24,0.45)" : "1px solid var(--draw-border-strong, var(--border))",
          boxShadow: "var(--draw-shadow-popover, 0 14px 36px rgba(13,18,28,0.16))",
          color: toast.kind === "error" ? "var(--draw-status-danger, #dc2626)" : "var(--draw-text-strong, var(--foreground))",
          fontSize: "12px",
          zIndex: 130
        },
        children: toast.text
      }
    ) : null
  ] });
}

// plugins/draw/src/styles/drawStyles.ts
var DRAW_PLUGIN_STYLE_ID = "dimo-draw-plugin-styles";
var DRAW_PLUGIN_CSS = `
.dimo-draw-root {
  --draw-font-ui: var(--font-ui, var(--font-sans, -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", "PingFang SC", "Microsoft YaHei", sans-serif));
  --draw-font-mono: var(--font-mono, "IBM Plex Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace);

  /* Dimo Tahoe Opaque Surfaces */
  --draw-surface-frame: var(--surface-topbar, #f4f4f4);
  --draw-surface-page: var(--surface-shell, #ffffff);
  --draw-surface-card: var(--surface-card-strong, #ffffff);
  --draw-surface-popover: var(--surface-popover, #ffffff);
  --draw-surface-bubble: var(--surface-topbar, #f4f4f4);
  --draw-surface-drawer: var(--surface-topbar, #f4f4f4);
  --draw-canvas-bg: #ffffff;
  --draw-canvas-dot: color-mix(in oklab, var(--text-muted, #737373) 22%, transparent);
  --draw-surface-control: rgba(0, 0, 0, 0.05);
  --draw-surface-control-hover: rgba(0, 0, 0, 0.09);
  --draw-surface-raised: var(--surface-raised-control, #ffffff);
  --draw-surface-raised-hover: #f5f5f5;
  --draw-surface-track: #e5e5e5;
  --draw-settings-page-bg: var(--surface-shell, #ffffff);
  --draw-settings-card-bg: var(--surface-settings-item, #f4f4f4);
  --draw-settings-divider: var(--settings-row-divider, rgba(0, 0, 0, 0.07));

  /* Ink Accent & Neutrals */
  --draw-ink-primary: hsl(var(--primary, 0 0% 10.6%));
  --draw-ink-primary-fg: hsl(var(--primary-foreground, 0 0% 100%));
  --draw-text-strong: var(--text-strong, #171717);
  --draw-text-muted: var(--text-muted, #525252);
  --draw-text-subtle: var(--text-muted, #737373);
  --draw-text-faint: #a3a3a3;
  --draw-border-subtle: var(--border-subtle, rgba(0, 0, 0, 0.08));
  --draw-border-strong: var(--border-strong, #d4d4d4);

  /* Ayu Semantic Status & Private Skill Green Token */
  --draw-status-success: #86b300;
  --draw-status-success-bg: rgba(134, 179, 0, 0.13);
  --draw-status-success-text: #445c00;
  --draw-skill-bg: rgba(22, 163, 74, 0.11);
  --draw-skill-border: rgba(22, 163, 74, 0.24);
  --draw-skill-fg: #15803d;
  --draw-status-warning: #f2ae49;
  --draw-status-warning-bg: rgba(242, 174, 73, 0.14);
  --draw-status-danger: #f51818;
  --draw-status-danger-bg: rgba(245, 24, 24, 0.11);
  --draw-status-info: #3b82f6;
  --draw-status-info-bg: rgba(59, 130, 246, 0.12);
  --draw-status-info-text: #1d4ed8;

  /* Astryx Tiered Radius */
  --draw-r-inner: 6px;
  --draw-r-control: 10px;
  --draw-r-container: 12px;
  --draw-r-composer: 20px;
  --draw-r-pill: 9999px;

  /* Floating Layer Shadows */
  --draw-shadow-popover: var(--shadow-popover, 0 14px 36px rgba(13, 18, 28, 0.16), 0 2px 6px rgba(13, 18, 28, 0.06));
  --draw-shadow-dock: 0 8px 26px rgba(13, 18, 28, 0.12), 0 1px 3px rgba(13, 18, 28, 0.06);
  --draw-shadow-composer: var(--shadow-composer, 0 3px 4px -3px rgba(13, 18, 28, 0.08), 0 8px 14px -6px rgba(13, 18, 28, 0.09));
  --draw-shadow-node: 0 2px 10px rgba(13, 18, 28, 0.07);
  --draw-shadow-node-hover: 0 10px 26px rgba(13, 18, 28, 0.12);
  --draw-shadow-btn: 0 1px 1px rgba(13, 18, 28, 0.08), 0 2px 4px rgba(13, 18, 28, 0.1);

  width: 100%; height: 100%; min-height: 0;
  display: flex; flex-direction: row; position: relative; overflow: hidden;
  background: var(--draw-surface-page); color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 13px; line-height: 1.45;
  -webkit-font-smoothing: antialiased; box-sizing: border-box;
}

.dark .dimo-draw-root, .dimo-draw-root.dark {
  --draw-surface-frame: var(--surface-topbar, #1b1b1b);
  --draw-surface-page: var(--surface-shell, #1b1b1b);
  --draw-surface-card: var(--surface-card-strong, #262626);
  --draw-surface-popover: var(--surface-popover, #262626);
  --draw-surface-bubble: var(--surface-card-strong, #262626);
  --draw-surface-drawer: #222222;
  --draw-canvas-bg: #1b1b1b;
  --draw-canvas-dot: color-mix(in oklab, var(--text-muted, #a3a3a3) 22%, transparent);
  --draw-surface-control: rgba(255, 255, 255, 0.06);
  --draw-surface-control-hover: rgba(255, 255, 255, 0.11);
  --draw-surface-raised: var(--surface-card-strong, #262626);
  --draw-surface-raised-hover: #2f2f2f;
  --draw-surface-track: #333333;
  --draw-settings-page-bg: var(--surface-shell, #1b1b1b);
  --draw-settings-card-bg: var(--surface-settings-item, #262626);
  --draw-settings-divider: var(--settings-row-divider, rgba(255, 255, 255, 0.09));
  --draw-text-strong: var(--text-strong, #fafafa);
  --draw-text-muted: var(--text-muted, #a3a3a3);
  --draw-text-subtle: #8a8a8a;
  --draw-text-faint: #666666;
  --draw-border-subtle: var(--border-subtle, rgba(255, 255, 255, 0.1));
  --draw-border-strong: var(--border-strong, #525252);
  --draw-status-success-text: #b7e342;
  --draw-status-info-text: #7fb3ff;
  --draw-skill-bg: rgba(74, 222, 128, 0.14);
  --draw-skill-border: rgba(74, 222, 128, 0.26);
  --draw-skill-fg: #86efac;
  --draw-shadow-popover: var(--shadow-popover, 0 18px 42px rgba(0, 0, 0, 0.48), 0 0 0 1px rgba(255, 255, 255, 0.08));
  --draw-shadow-dock: 0 12px 32px rgba(0, 0, 0, 0.44), 0 0 0 1px rgba(255, 255, 255, 0.08);
  --draw-shadow-composer: var(--shadow-composer, 0 6px 18px rgba(0, 0, 0, 0.34));
  --draw-shadow-node: 0 4px 14px rgba(0, 0, 0, 0.32);
  --draw-shadow-node-hover: 0 12px 30px rgba(0, 0, 0, 0.46);
}

.dimo-draw-root *, .dimo-draw-root *::before, .dimo-draw-root *::after { box-sizing: border-box; }
.dimo-draw-root button:focus,
.dimo-draw-root textarea:focus,
.dimo-draw-root input:focus,
.dimo-draw-root select:focus,
.dimo-draw-root [contenteditable]:focus,
.dimo-draw-root [role="button"]:focus {
  outline: none !important;
  box-shadow: none !important;
}
.dimo-draw-root button:focus-visible {
  outline: none !important;
  box-shadow: 0 0 0 2px rgba(128, 128, 128, 0.16) !important;
}
.dimo-draw-root .dimo-draw-tnum { font-variant-numeric: tabular-nums; }
.dimo-draw-root .dimo-draw-mono { font-family: var(--draw-font-mono); }
.dimo-draw-root .dimo-draw-ic { flex-shrink: 0; display: inline-block; vertical-align: middle; }

/* Standalone Settings Wrapper (inside Dimo Settings Window) */
.dimo-draw-root.dimo-draw-standalone-settings {
  display: block;
  overflow-y: auto;
  background: var(--draw-settings-page-bg);
}

/* ==================== LEFT CENTERED FLOATING CAPSULE RAIL (INSIDE LEFT OF CANVAS) ==================== */
.dimo-draw-root .dimo-draw-rail-floating {
  position: absolute;
  left: 14px;
  top: 50%;
  transform: translateY(-50%);
  z-index: 40;
  user-select: none;
  pointer-events: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
}
.dimo-draw-root .dimo-draw-rail-pill {
  padding: 5px;
  background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-subtle);
  border-radius: 18px;
  box-shadow: 0 4px 16px rgba(13, 18, 28, 0.08), 0 1px 3px rgba(13, 18, 28, 0.04);
  display: flex; flex-direction: column; align-items: center; gap: 6px;
}
.dimo-draw-root .dimo-draw-rail-btn {
  width: 34px; height: 38px; padding: 0; border: none; background: transparent;
  color: var(--draw-text-muted); border-radius: 12px;
  cursor: pointer; display: inline-flex; align-items: center; justify-content: center;
  transition: background 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-rail-btn:hover { background: var(--draw-surface-control); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-rail-btn.active { background: var(--draw-surface-track); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-main {
  flex: 1; min-width: 0; min-height: 0; display: flex; position: relative; overflow: hidden;
  background: var(--draw-surface-page);
}
.dimo-draw-root .dimo-draw-main--with-rail-offset {
  padding-left: 64px;
}

/* ==================== REUSABLE CONTROLS ==================== */
.dimo-draw-root .dimo-draw-btn {
  height: 32px; padding: 0 12px; border-radius: var(--draw-r-control);
  font-size: 12px; font-weight: 500; font-family: var(--draw-font-ui); cursor: pointer;
  display: inline-flex; align-items: center; justify-content: center; gap: 5px; white-space: nowrap;
  transition: background 140ms ease-out, border-color 140ms ease-out, opacity 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-btn:disabled { opacity: 0.45; cursor: not-allowed; }
.dimo-draw-root .dimo-draw-btn-primary {
  background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg);
  border: 1px solid transparent; box-shadow: var(--draw-shadow-btn);
}
.dimo-draw-root .dimo-draw-btn-primary:hover:not(:disabled) { opacity: 0.9; }
.dimo-draw-root .dimo-draw-btn-secondary {
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  border: 1px solid var(--draw-border-subtle);
}
.dimo-draw-root .dimo-draw-btn-secondary:hover:not(:disabled) { background: var(--draw-surface-raised-hover); }
.dimo-draw-root .dimo-draw-btn-ghost { background: transparent; color: var(--draw-text-muted); border: 1px solid transparent; }
.dimo-draw-root .dimo-draw-btn-ghost:hover:not(:disabled) { background: var(--draw-surface-control); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-btn-danger { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); border: 1px solid transparent; }
.dimo-draw-root .dimo-draw-btn-sm { height: 28px; padding: 0 10px; font-size: 12px; border-radius: 9px; }
.dimo-draw-root .dimo-draw-btn-xs { height: 22px; padding: 0 6px; font-size: 11px; border-radius: 6px; }
.dimo-draw-root .dimo-draw-btn-icon { width: 28px; height: 28px; padding: 0; }

.dimo-draw-root .dimo-draw-badge {
  display: inline-flex; align-items: center; gap: 4px; height: 20px; padding: 0 7px;
  border-radius: var(--draw-r-pill); font-size: 10px; font-weight: 500;
  background: var(--draw-surface-control); color: var(--draw-text-muted); white-space: nowrap;
}
.dimo-draw-root .dimo-draw-badge-cli { background: var(--draw-status-info-bg); color: var(--draw-status-info-text); }
.dimo-draw-root .dimo-draw-badge-ok { background: var(--draw-status-success-bg); color: var(--draw-status-success-text); }
.dimo-draw-root .dimo-draw-badge-warn { background: var(--draw-status-warning-bg); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-badge-danger { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-badge-default {
  background: var(--draw-ink-primary);
  color: var(--draw-ink-primary-fg);
}

/* ==================== DIMO TAHOE CUSTOM CONTROLS (SELECT, CHECKBOX, SLIDER, MODAL) ==================== */
.dimo-draw-root .dimo-draw-tahoe-select {
  position: relative;
  display: inline-flex;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger {
  width: 100%;
  height: 32px;
  padding: 0 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  transition: border-color 140ms ease-out, background 140ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-select.is-sm .dimo-draw-tahoe-select-trigger {
  height: 28px;
  padding: 0 9px;
  border-radius: 8px;
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger:hover:not(:disabled),
.dimo-draw-root .dimo-draw-tahoe-select-trigger.open {
  border-color: var(--draw-border-strong);
  background: var(--draw-surface-raised-hover);
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.dimo-draw-root .dimo-draw-tahoe-select-label {
  min-width: 0;
  flex: 1;
  text-align: left;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-tahoe-select-caret {
  color: var(--draw-text-muted);
  transition: transform 140ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-select-trigger.open .dimo-draw-tahoe-select-caret {
  transform: rotate(180deg);
}
.dimo-draw-root .dimo-draw-tahoe-select-menu {
  position: absolute;
  top: calc(100% + 5px);
  left: 0;
  min-width: 100%;
  max-height: 240px;
  overflow-y: auto;
  padding: 4px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-popover);
  box-shadow: var(--draw-shadow-popover);
  z-index: 80;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.dimo-draw-root .dimo-draw-tahoe-select-menu.align-right {
  left: auto;
  right: 0;
}
.dimo-draw-root .dimo-draw-tahoe-select-item {
  width: 100%;
  min-height: 28px;
  padding: 4px 8px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  text-align: left;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-select-item:hover:not(:disabled) {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-tahoe-select-item.active {
  background: var(--draw-surface-control-hover);
  font-weight: 500;
}
.dimo-draw-root .dimo-draw-tahoe-select-item-main {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex: 1;
}
.dimo-draw-root .dimo-draw-tahoe-select-item-text {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-tahoe-select-empty {
  padding: 8px;
  font-size: 12px;
  color: var(--draw-text-muted);
  text-align: center;
}

/* Custom Tahoe Checkbox */
.dimo-draw-root .dimo-draw-tahoe-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 4px 2px 0;
  border: none;
  background: transparent;
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  cursor: pointer;
  user-select: none;
}
.dimo-draw-root .dimo-draw-tahoe-check:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.dimo-draw-root .dimo-draw-tahoe-check-box {
  width: 16px;
  height: 16px;
  border-radius: 5px;
  border: 1px solid var(--draw-border-strong);
  background: var(--draw-surface-raised);
  color: var(--draw-ink-primary-fg);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  transition: background 130ms ease-out, border-color 130ms ease-out;
}
.dimo-draw-root .dimo-draw-tahoe-check:hover:not(:disabled) .dimo-draw-tahoe-check-box {
  border-color: var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-tahoe-check.checked .dimo-draw-tahoe-check-box {
  background: var(--draw-ink-primary);
  border-color: var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-tahoe-check-label {
  font-size: 11px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-tahoe-check.checked .dimo-draw-tahoe-check-label {
  color: var(--draw-text-strong);
}

/* Custom Tahoe Range Slider (immune to host global input box styles) */
.dimo-draw-root .dimo-draw-slider-wrap {
  position: relative;
  flex: 1;
  height: 22px;
  display: flex;
  align-items: center;
}
.dimo-draw-root .dimo-draw-slider-wrap.disabled {
  opacity: 0.42;
  pointer-events: none;
}
.dimo-draw-root .dimo-draw-slider-track {
  width: 100%;
  height: 4px;
  border-radius: 9999px;
  background: var(--draw-surface-track);
  overflow: hidden;
  pointer-events: none;
}
.dimo-draw-root .dimo-draw-slider-fill {
  height: 100%;
  border-radius: 9999px;
  background: var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-slider-thumb {
  position: absolute;
  top: 50%;
  width: 15px;
  height: 15px;
  border-radius: 50%;
  transform: translate(-50%, -50%);
  background: var(--draw-surface-raised);
  border: 1.5px solid var(--draw-ink-primary);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.16);
  pointer-events: none;
  transition: transform 110ms ease-out;
}
.dimo-draw-root .dimo-draw-slider-wrap:hover .dimo-draw-slider-thumb {
  transform: translate(-50%, -50%) scale(1.08);
}
.dimo-draw-root .dimo-draw-slider-native {
  position: absolute !important;
  inset: 0 !important;
  width: 100% !important;
  height: 100% !important;
  margin: 0 !important;
  padding: 0 !important;
  border: none !important;
  background: transparent !important;
  opacity: 0 !important;
  cursor: pointer !important;
  box-shadow: none !important;
  -webkit-appearance: none !important;
  appearance: none !important;
}

/* Provider Drag-to-Reorder Handle & Drop Target */
.dimo-draw-root .dimo-draw-provider-lead {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  flex: 1 1 260px;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-drag-handle {
  width: 20px;
  height: 22px;
  margin-top: 1px;
  border-radius: 5px;
  color: var(--draw-text-faint);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: grab;
  flex-shrink: 0;
  transition: color 130ms ease-out, background 130ms ease-out;
}
.dimo-draw-root .dimo-draw-drag-handle:hover {
  color: var(--draw-text-strong);
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-settings-item.is-dragging {
  opacity: 0.45;
}
.dimo-draw-root .dimo-draw-settings-item.is-drag-over {
  box-shadow: inset 0 2px 0 0 var(--draw-ink-primary);
}

/* Confirmation Modal Dialog */
.dimo-draw-root .dimo-draw-modal-backdrop {
  position: fixed;
  inset: 0;
  z-index: 140;
  background: rgba(15, 18, 25, 0.36);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
}
.dimo-draw-root .dimo-draw-modal {
  width: min(380px, 100%);
  background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-subtle);
  border-radius: 14px;
  box-shadow: var(--draw-shadow-popover);
  padding: 18px 20px 16px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.dimo-draw-root .dimo-draw-modal-title {
  font-size: 14px;
  font-weight: 600;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-modal-body {
  font-size: 13px;
  line-height: 1.55;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-modal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 6px;
}

/* Inline $Skill Green Token (Message Stream + Composer ContentEditable) */
.dimo-draw-root .dimo-draw-skill-token {
  display: inline-flex; align-items: center; gap: 3px; padding: 0 6px; height: 20px;
  border-radius: var(--draw-r-inner); background: var(--draw-skill-bg);
  border: 1px solid var(--draw-skill-border); color: var(--draw-skill-fg);
  font-size: 12px; font-weight: 500; vertical-align: middle; margin: 0 2px; line-height: 1;
  user-select: none;
}
.dimo-draw-root .dimo-draw-skill-token--inline {
  margin: 0 2px 1px;
  vertical-align: baseline;
  transform: translateY(-0.5px);
}
.dimo-draw-root .dimo-draw-skill-token .dimo-draw-ic { width: 11px; height: 11px; }
.dimo-draw-root .dimo-draw-token-x {
  border: none; background: none; color: inherit; opacity: 0.72; cursor: pointer;
  padding: 0 0 0 2px; display: inline-flex; align-items: center; line-height: 1;
}
.dimo-draw-root .dimo-draw-token-x:hover { opacity: 1; }

.dimo-draw-root .dimo-draw-switch {
  width: 32px; height: 18px; border-radius: var(--draw-r-pill);
  background: var(--draw-surface-track); border: none; position: relative;
  cursor: pointer; flex-shrink: 0; transition: background 140ms ease-out, opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-switch::after {
  content: ""; position: absolute; width: 14px; height: 14px; border-radius: 50%;
  background: var(--draw-surface-raised); top: 2px; left: 2px;
  transition: transform 140ms ease-out; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.22);
}
.dimo-draw-root .dimo-draw-switch.on { background: var(--draw-ink-primary); }
.dimo-draw-root .dimo-draw-switch.on::after { transform: translateX(14px); background: var(--draw-ink-primary-fg); }
.dimo-draw-root .dimo-draw-switch:disabled { opacity: 0.38; cursor: not-allowed; }

.dimo-draw-root .dimo-draw-seg-control {
  display: inline-flex; background: var(--draw-surface-control); padding: 2px; border-radius: 8px; gap: 2px;
}
.dimo-draw-root .dimo-draw-seg-item {
  height: 24px; padding: 0 9px; border: none; background: transparent;
  color: var(--draw-text-muted); font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  border-radius: 6px; cursor: pointer; transition: background 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-seg-item.active {
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
}
.dimo-draw-root .dimo-draw-toolbar-group { display: flex; align-items: center; gap: 6px; }

/* ==================== STUDIO SPLIT VIEW (LEFT CANVAS + RESIZER + RIGHT CHAT) ==================== */
.dimo-draw-root .dimo-draw-studio {
  display: flex; width: 100%; height: 100%; min-height: 0; overflow: hidden;
  background: var(--draw-surface-page);
}
.dimo-draw-root .dimo-draw-studio.is-resizing {
  user-select: none;
  cursor: col-resize;
}
.dimo-draw-root .dimo-draw-resizer {
  width: 9px;
  flex-shrink: 0;
  cursor: col-resize;
  display: flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  position: relative;
  z-index: 20;
  touch-action: none;
}
.dimo-draw-root .dimo-draw-resizer-grip {
  width: 1px;
  height: calc(100% - 24px);
  border-radius: 9999px;
  background: var(--draw-border-strong);
  transition: background 140ms ease-out, width 140ms ease-out;
}
.dimo-draw-root .dimo-draw-resizer:hover .dimo-draw-resizer-grip {
  background: var(--draw-text-subtle);
  width: 2px;
}
.dimo-draw-root .dimo-draw-resizer.active .dimo-draw-resizer-grip {
  background: var(--draw-ink-primary);
  width: 2px;
}
.dimo-draw-root .dimo-draw-chat {
  width: 400px; min-width: 320px; max-width: 680px; flex-shrink: 0;
  background: var(--draw-surface-page);
  display: flex; flex-direction: column; min-height: 0; position: relative; z-index: 32;
}

/* ZERO horizontal divider line beneath chat header */
.dimo-draw-root .dimo-draw-chat-header {
  height: 44px; padding: 4px 14px 0; flex-shrink: 0;
  display: flex; align-items: center; justify-content: space-between; gap: 8px;
}
.dimo-draw-root .dimo-draw-header-provider-select {
  width: auto;
  max-width: 152px;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-tahoe-select-trigger {
  height: 26px;
  padding: 0 7px;
  font-size: 11px;
  gap: 5px;
  border-radius: 8px;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-badge {
  display: none;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-tahoe-select-menu {
  min-width: 210px;
}
.dimo-draw-root .dimo-draw-header-provider-select .dimo-draw-tahoe-select-menu .dimo-draw-badge {
  display: inline-flex;
}
.dimo-draw-root .dimo-draw-system-notice {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 2px 0;
}
.dimo-draw-root .dimo-draw-system-notice-pill {
  display: inline-flex;
  align-items: center;
  padding: 3px 10px;
  border-radius: var(--draw-r-pill);
  background: var(--draw-surface-frame);
  color: var(--draw-text-subtle);
  font-size: 11px;
  line-height: 1.4;
}
.dimo-draw-root .dimo-draw-record-title-wrap { display: flex; align-items: center; gap: 7px; min-width: 0; flex: 1; }
.dimo-draw-root .dimo-draw-save-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--draw-status-success); flex-shrink: 0; }
.dimo-draw-root .dimo-draw-record-title {
  font-size: 13px; font-weight: 600; color: var(--draw-text-strong);
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
  background: transparent; border: 1px solid transparent; border-radius: 6px;
  padding: 2px 5px; margin-left: -5px; cursor: text; min-width: 0; text-align: left;
  font-family: var(--draw-font-ui);
}
.dimo-draw-root .dimo-draw-record-title:hover { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-record-title-input {
  font-size: 13px; font-weight: 600; color: var(--draw-text-strong);
  background: var(--draw-surface-raised); border: 1px solid var(--draw-border-strong);
  border-radius: 6px; padding: 2px 6px; outline: none; min-width: 0; flex: 1;
  font-family: var(--draw-font-ui);
}

.dimo-draw-root .dimo-draw-chat-stream {
  flex: 1; min-height: 0; overflow-y: auto; padding: 12px 14px 10px;
  display: flex; flex-direction: column; gap: 16px; user-select: text;
}
.dimo-draw-root .dimo-draw-chat-empty {
  margin: auto 0; padding: 20px 12px; text-align: center;
  color: var(--draw-text-muted); font-size: 12px; line-height: 1.6;
}

/* Sent Attachments ABOVE User Message Bubble */
.dimo-draw-root .dimo-draw-user-turn { display: flex; flex-direction: column; align-items: flex-end; gap: 6px; width: 100%; }
.dimo-draw-root .dimo-draw-sent-attachments { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 6px; max-width: 92%; }
.dimo-draw-root .dimo-draw-sent-thumb {
  position: relative; width: 64px; height: 64px; border-radius: 10px; overflow: hidden; padding: 0;
  border: 1px solid var(--draw-border-subtle); background: var(--draw-surface-raised);
  cursor: pointer; transition: opacity 140ms ease-out, border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-sent-thumb:hover { opacity: 0.92; border-color: var(--draw-border-strong); }
.dimo-draw-root .dimo-draw-sent-thumb img { width: 100%; height: 100%; object-fit: cover; display: block; }
.dimo-draw-root .dimo-draw-msg-bubble {
  max-width: 92%; background: var(--draw-surface-bubble); border-radius: 16px 16px 5px 16px;
  padding: 9px 12px; font-size: 13px; color: var(--draw-text-strong);
  line-height: 1.55; word-break: break-word; white-space: pre-wrap;
}
.dimo-draw-root .dimo-draw-anno-summary-list { margin-top: 7px; display: flex; flex-direction: column; gap: 4px; }
.dimo-draw-root .dimo-draw-anno-summary-item {
  display: flex; align-items: flex-start; gap: 6px; font-size: 11px;
  color: var(--draw-text-muted); background: var(--draw-surface-raised); border-radius: 7px; padding: 4px 8px;
}
.dimo-draw-root .dimo-draw-anno-num {
  width: 16px; height: 16px; border-radius: 50%; background: var(--draw-status-danger);
  color: #ffffff; font-size: 10px; font-weight: 600; flex-shrink: 0;
  display: inline-flex; align-items: center; justify-content: center; font-variant-numeric: tabular-nums;
}

.dimo-draw-root .dimo-draw-assistant { display: flex; flex-direction: column; gap: 7px; max-width: 100%; }
.dimo-draw-root .dimo-draw-assistant-row {
  display: flex; align-items: baseline; justify-content: space-between; gap: 10px;
}
.dimo-draw-root .dimo-draw-assistant-time {
  font-size: 11px; color: var(--draw-text-subtle); flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-msg-text {
  font-size: 13px; color: var(--draw-text-strong); line-height: 1.55;
  white-space: pre-wrap; word-break: break-word;
}
.dimo-draw-root .dimo-draw-result-card {
  background: var(--draw-surface-frame); border: 1px solid var(--draw-border-subtle);
  border-radius: 14px; padding: 6px;
  display: flex; flex-direction: column; gap: 6px;
  max-width: 100%;
}
.dimo-draw-root .dimo-draw-result-card.single {
  width: fit-content;
  align-self: flex-start;
}
.dimo-draw-root .dimo-draw-result-status {
  display: flex; align-items: center; padding: 0 2px;
}
.dimo-draw-root .dimo-draw-thumb-grid {
  display: grid; grid-template-columns: repeat(2, minmax(0, 1fr));
  align-items: start; gap: 6px;
}
.dimo-draw-root .dimo-draw-thumb-grid.single {
  display: flex;
}
.dimo-draw-root .dimo-draw-chat-thumb {
  position: relative; border-radius: 9px; overflow: hidden; cursor: pointer;
  background: var(--draw-surface-page);
  border: 1px solid var(--draw-border-subtle); padding: 0;
  display: block; line-height: 0; width: 100%;
  transition: border-color 140ms ease-out, opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-thumb-grid.single .dimo-draw-chat-thumb {
  width: auto;
  max-width: 100%;
}
.dimo-draw-root .dimo-draw-chat-thumb:hover { border-color: var(--draw-border-strong); opacity: 0.96; }
.dimo-draw-root .dimo-draw-chat-thumb img {
  display: block; width: 100%; height: auto; max-height: 220px; object-fit: contain;
}
.dimo-draw-root .dimo-draw-thumb-grid.single .dimo-draw-chat-thumb img {
  width: auto; max-width: 100%; max-height: 280px; height: auto;
}
.dimo-draw-root .dimo-draw-chat-thumb-state {
  min-height: 88px; border-radius: 9px; border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-page); padding: 10px; text-align: center;
  display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 5px;
  font-size: 11px; color: var(--draw-text-muted);
}

/* In-Stream Generating Indicator (Aligned with Dimo PixelGridLoader + Shimmer + Elapsed) */
@keyframes dimo-draw-pixel-wave {
  0%, 100% { opacity: 0.2; }
  40% { opacity: 0.95; }
}
@keyframes dimo-draw-shimmer {
  0% { background-position: 100% 0; }
  100% { background-position: -100% 0; }
}
.dimo-draw-root .dimo-draw-stream-generating {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 4px 2px;
  font-size: 13px;
  line-height: 1.4;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-pixel-grid {
  display: inline-grid;
  grid-template-columns: repeat(3, 3.5px);
  grid-template-rows: repeat(3, 3.5px);
  gap: 1.5px;
  flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-pixel-cell {
  width: 3.5px;
  height: 3.5px;
  border-radius: 1px;
  background: var(--draw-text-strong);
  opacity: 0.2;
  animation: dimo-draw-pixel-wave 650ms ease-in-out infinite;
}
.dimo-draw-root .dimo-draw-shimmer-text {
  font-weight: 500;
  color: var(--draw-text-muted);
  background: linear-gradient(
    90deg,
    var(--draw-text-subtle) 0%,
    var(--draw-text-strong) 48%,
    var(--draw-text-subtle) 100%
  );
  background-size: 220% 100%;
  -webkit-background-clip: text;
  background-clip: text;
  -webkit-text-fill-color: transparent;
  animation: dimo-draw-shimmer 2.1s linear infinite;
}
.dimo-draw-root .dimo-draw-stream-elapsed {
  font-size: 12px;
  color: var(--draw-text-subtle);
}

/* ==================== COMPOSER STACK & DIMO COMPOSER DRAWER ==================== */
.dimo-draw-root .dimo-draw-composer-stack {
  padding: 6px 12px 12px; background: var(--draw-surface-page); position: relative; flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-attachment-drawer {
  position: relative;
  z-index: 1;
  margin: 0 0 calc(var(--draw-r-composer) * -1) 0;
  padding: 8px 14px calc(var(--draw-r-composer) + 12px);
  background: var(--draw-surface-drawer);
  border: 1px solid var(--draw-border-subtle);
  border-bottom: none;
  border-radius: var(--draw-r-composer) var(--draw-r-composer) 0 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.dimo-draw-root .dimo-draw-attachment-drawer.is-collapsed {
  padding: 7px 14px calc(var(--draw-r-composer) + 8px);
  gap: 0;
}
.dimo-draw-root .dimo-draw-drawer-handle-btn {
  width: 100%;
  border: none;
  background: transparent;
  padding: 2px 0;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 4px;
}
.dimo-draw-root .dimo-draw-drawer-handle-bar {
  width: 28px;
  height: 3px;
  border-radius: 9999px;
  background: var(--draw-text-subtle);
  opacity: 0.55;
  transition: opacity 130ms ease-out, width 130ms ease-out;
}
.dimo-draw-root .dimo-draw-drawer-handle-btn:hover .dimo-draw-drawer-handle-bar {
  opacity: 0.9;
  width: 34px;
}
.dimo-draw-root .dimo-draw-drawer-collapsed-meta {
  font-size: 11px;
  color: var(--draw-text-muted);
  line-height: 1.3;
}
.dimo-draw-root .dimo-draw-drawer-row {
  display: flex;
  align-items: center;
  gap: 8px;
  overflow-x: auto;
  padding: 2px 0;
}
.dimo-draw-root .dimo-draw-drawer-card {
  position: relative;
  width: 64px;
  height: 64px;
  border-radius: 10px;
  overflow: hidden;
  border: 1px solid var(--draw-border-subtle);
  flex-shrink: 0;
  background: var(--draw-surface-raised);
}
.dimo-draw-root .dimo-draw-drawer-card img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}
.dimo-draw-root .dimo-draw-drawer-remove {
  position: absolute;
  top: 4px;
  right: 4px;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 1px solid var(--draw-border-subtle);
  background: rgba(255, 255, 255, 0.92);
  color: #171717;
  box-shadow: 0 1px 3px rgba(13, 18, 28, 0.14);
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  transition: background 120ms ease-out, transform 120ms ease-out;
}
.dimo-draw-root .dimo-draw-drawer-remove:hover {
  background: #ffffff;
  transform: scale(1.04);
}
.dark .dimo-draw-root .dimo-draw-drawer-remove,
.dimo-draw-root.dark .dimo-draw-drawer-remove {
  background: rgba(38, 38, 38, 0.92);
  color: #fafafa;
}
.dark .dimo-draw-root .dimo-draw-drawer-remove:hover,
.dimo-draw-root.dark .dimo-draw-drawer-remove:hover {
  background: #333333;
}

.dimo-draw-root .dimo-draw-composer-box {
  background: var(--draw-surface-card); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-composer); box-shadow: var(--draw-shadow-composer);
  padding: 12px 14px 10px; display: flex; flex-direction: column; gap: 8px;
  position: relative; z-index: 35; transition: border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-composer-box:focus-within { border-color: var(--draw-border-strong); }
.dimo-draw-root .dimo-draw-composer-box.drag-over { border-color: var(--draw-status-info); }

.dimo-draw-root .dimo-draw-batch-drawer {
  background: var(--draw-surface-frame); border-radius: 10px; padding: 8px;
  display: flex; flex-direction: column; gap: 6px;
}
.dimo-draw-root .dimo-draw-batch-head {
  display: flex; justify-content: space-between; align-items: center;
  font-size: 11px; font-weight: 500; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-batch-lines {
  width: 100%; min-height: 56px; border: 1px solid var(--draw-border-subtle); border-radius: 7px;
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  font-family: var(--draw-font-mono); font-size: 11px; line-height: 1.5;
  padding: 6px 8px; resize: vertical; outline: none;
}
.dimo-draw-root .dimo-draw-batch-lines:focus { border-color: var(--draw-border-strong); }

/* ContentEditable Inline-Token Composer Editor (Non-clipping caret padding, zero black outline) */
.dimo-draw-root .dimo-draw-editor {
  width: 100%;
  min-height: 44px;
  max-height: 132px;
  overflow-y: auto;
  padding: 4px 2px;
  margin: 0;
  border: none !important;
  outline: none !important;
  box-shadow: none !important;
  background: transparent;
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 13px;
  line-height: 1.6;
  white-space: pre-wrap;
  word-break: break-word;
  position: relative;
  cursor: text;
}
.dimo-draw-root .dimo-draw-editor[data-empty="true"]::before {
  content: attr(data-placeholder);
  color: var(--draw-text-faint);
  pointer-events: none;
  position: absolute;
  top: 4px;
  left: 2px;
  right: 2px;
}

.dimo-draw-root .dimo-draw-composer-bar { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
.dimo-draw-root .dimo-draw-composer-tools { display: flex; align-items: center; gap: 4px; flex-wrap: wrap; }
.dimo-draw-root .dimo-draw-tool-anchor { position: relative; display: inline-flex; align-items: center; }
.dimo-draw-root .dimo-draw-tool-trigger {
  height: 26px; padding: 0 8px; border-radius: 8px;
  border: 1px solid var(--draw-border-subtle); background: var(--draw-surface-raised);
  color: var(--draw-text-muted); font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  cursor: pointer; display: inline-flex; align-items: center; gap: 4px;
  transition: background 140ms ease-out, color 140ms ease-out, border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-tool-trigger:hover { background: var(--draw-surface-raised-hover); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-tool-trigger.active {
  border-color: var(--draw-border-strong); color: var(--draw-text-strong); background: var(--draw-surface-control-hover);
}

/* Right-Column Composer Popovers (Aligned right; submenus cascade LEFT into the canvas) */
.dimo-draw-root .dimo-draw-popover {
  position: absolute; bottom: calc(100% + 6px); right: 12px; left: auto;
  width: min(334px, calc(100% - 24px)); max-height: min(480px, 68vh); overflow-y: auto;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 12px; z-index: 45; display: flex; flex-direction: column; gap: 11px;
}
.dimo-draw-root .dimo-draw-param-menu {
  position: absolute; bottom: calc(100% + 8px); left: 0; right: auto;
  width: 244px; overflow: visible;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 5px; z-index: 50; display: flex; flex-direction: column; gap: 2px;
}
.dimo-draw-root .dimo-draw-param-menu-title {
  padding: 5px 9px 4px;
  font-size: 12px;
  font-weight: 600;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-param-menu-item-wrap { position: relative; }
.dimo-draw-root .dimo-draw-param-menu-row {
  width: 100%; height: 32px; padding: 0 9px; border: none; border-radius: 8px;
  background: transparent; color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 12px; cursor: pointer;
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-param-menu-row:hover,
.dimo-draw-root .dimo-draw-param-menu-row.active { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-param-menu-row.disabled { opacity: 0.45; }
.dimo-draw-root .dimo-draw-param-menu-val {
  display: inline-flex; align-items: center; gap: 4px; min-width: 0;
  font-size: 11px; color: var(--draw-text-muted); max-width: 132px;
}
.dimo-draw-root .dimo-draw-param-menu-val > span {
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-param-submenu {
  position: absolute; right: calc(100% + 7px); left: auto; bottom: -5px;
  width: 248px; max-height: 320px; overflow-y: auto;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 8px; z-index: 55; display: flex; flex-direction: column; gap: 6px;
}
.dimo-draw-root .dimo-draw-submenu-group-label {
  font-size: 10px; font-weight: 600; color: var(--draw-text-subtle);
  padding: 4px 6px 2px; letter-spacing: 0.01em;
}
.dimo-draw-root .dimo-draw-submenu-option {
  width: 100%; min-height: 29px; padding: 4px 8px; border: none; border-radius: 7px;
  background: transparent; color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 12px; cursor: pointer;
  display: flex; align-items: center; justify-content: space-between; gap: 8px; text-align: left;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-submenu-option:hover:not(:disabled) { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-submenu-option.active {
  background: var(--draw-surface-control-hover); font-weight: 600;
}
.dimo-draw-root .dimo-draw-submenu-option:disabled { opacity: 0.38; cursor: not-allowed; text-decoration: line-through; }

/* Compact Dimo / SlashCommand-style Skill Trigger Menu */
.dimo-draw-root .dimo-draw-command-menu {
  position: absolute; bottom: calc(100% + 6px); right: 12px; left: 12px;
  max-height: min(20rem, 40vh);
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-control); box-shadow: 0 8px 24px rgba(13, 18, 28, 0.1);
  padding: 4px; z-index: 52; display: flex; flex-direction: column;
}
.dimo-draw-root .dimo-draw-command-list {
  display: flex; flex-direction: column; gap: 1px; overflow-y: auto; max-height: min(19rem, 38vh);
}
.dimo-draw-root .dimo-draw-command-row {
  width: 100%; min-height: 28px; padding: 4px 8px; border: none; border-radius: 7px;
  background: transparent; color: var(--draw-text-strong);
  font-family: var(--draw-font-ui); font-size: 12px; line-height: 16px; cursor: pointer;
  display: flex; align-items: baseline; gap: 12px; text-align: left;
  transition: background-color 140ms ease, color 140ms ease;
}
.dimo-draw-root .dimo-draw-command-row:hover,
.dimo-draw-root .dimo-draw-command-row.active {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-command-name {
  font-weight: 500; color: var(--draw-text-strong);
  min-width: 0; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-command-desc {
  margin-left: auto; min-width: 0; flex: 1; font-size: 12px; line-height: 16px;
  color: var(--draw-text-muted);
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis; text-align: right;
}
.dimo-draw-root .dimo-draw-command-empty {
  padding: 8px; font-size: 12px; color: var(--draw-text-muted); text-align: center;
}

.dimo-draw-root .dimo-draw-popover-title {
  display: flex; align-items: center; justify-content: space-between;
  font-size: 12px; font-weight: 600; color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-param-row { display: flex; flex-direction: column; gap: 5px; }
.dimo-draw-root .dimo-draw-param-label {
  display: flex; justify-content: space-between; align-items: center;
  font-size: 11px; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-seg-grid { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 4px; }
.dimo-draw-root .dimo-draw-seg-grid.cols-3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
.dimo-draw-root .dimo-draw-seg-btn {
  height: 26px; border-radius: 7px; border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised); color: var(--draw-text-muted);
  font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  cursor: pointer; font-variant-numeric: tabular-nums;
  transition: background 140ms ease-out, color 140ms ease-out, opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-seg-btn:hover:not(:disabled) { background: var(--draw-surface-raised-hover); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-seg-btn.active { background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg); border-color: transparent; }
.dimo-draw-root .dimo-draw-seg-btn:disabled { opacity: 0.34; cursor: not-allowed; text-decoration: line-through; }

.dimo-draw-root .dimo-draw-select, .dimo-draw-root .dimo-draw-input {
  height: 30px; border-radius: 8px; border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  font-size: 12px; padding: 0 8px; outline: none; font-family: var(--draw-font-ui); width: 100%;
}
.dimo-draw-root .dimo-draw-select:focus, .dimo-draw-root .dimo-draw-input:focus { border-color: var(--draw-border-strong); }
.dimo-draw-root .dimo-draw-param-inline { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px; }
.dimo-draw-root .dimo-draw-param-inline.disabled { opacity: 0.48; }
.dimo-draw-root .dimo-draw-range { width: 100%; accent-color: var(--draw-ink-primary); cursor: pointer; }
.dimo-draw-root .dimo-draw-range:disabled { opacity: 0.4; cursor: not-allowed; }
.dimo-draw-root .dimo-draw-cta-box {
  background: var(--draw-surface-frame); border: 1px solid var(--draw-border-subtle);
  border-radius: 9px; padding: 9px 10px; display: flex; flex-direction: column; gap: 7px;
  font-size: 11px; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-cap-note {
  font-size: 11px; color: var(--draw-text-muted); background: var(--draw-surface-frame);
  padding: 6px 8px; border-radius: 7px; line-height: 1.4;
}
.dimo-draw-root .dimo-draw-asset-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 6px; }
.dimo-draw-root .dimo-draw-asset-pick {
  border: 1px solid var(--draw-border-subtle); background: var(--draw-surface-frame);
  border-radius: 8px; overflow: hidden; padding: 0; cursor: pointer;
  display: flex; flex-direction: column; text-align: left;
}
.dimo-draw-root .dimo-draw-asset-pick:hover { border-color: var(--draw-ink-primary); }
.dimo-draw-root .dimo-draw-asset-pick img { width: 100%; aspect-ratio: 16 / 10; object-fit: cover; display: block; }
.dimo-draw-root .dimo-draw-asset-pick span {
  font-size: 10px; color: var(--draw-text-strong); padding: 4px 5px;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}

/* ==================== INFINITE CANVAS (LEFT SIDE, PURE WHITE BG, NO BORDER, WORKSPACE SVG DOTS) ==================== */
.dimo-draw-root .dimo-draw-canvas {
  flex: 1; min-width: 0; min-height: 0; position: relative; overflow: hidden;
  background: var(--draw-canvas-bg); cursor: default; user-select: none;
  margin: 0;
  border-radius: 0 16px 16px 0;
  border: none;
}
.dimo-draw-root .dimo-draw-canvas.space-pan { cursor: grab; }
.dimo-draw-root .dimo-draw-canvas[data-panning="true"],
.dimo-draw-root .dimo-draw-canvas.panning { cursor: grabbing; }
.dimo-draw-root .dimo-draw-canvas[data-panning="true"] .dimo-draw-canvas-world { pointer-events: none; }
.dimo-draw-root .dimo-draw-marquee {
  position: absolute;
  pointer-events: none;
  z-index: 22;
  background: hsl(var(--primary, 0 0% 10.6%) / 0.08);
  border: 1px solid hsl(var(--primary, 0 0% 10.6%) / 0.45);
  border-radius: 4px;
}
.dimo-draw-root .dimo-draw-canvas-dots-wrap {
  position: absolute;
  inset: 0;
  overflow: hidden;
  pointer-events: none;
  contain: strict;
}
.dimo-draw-root .dimo-draw-canvas-dots {
  position: absolute; top: 0; left: 0; pointer-events: none;
  display: block; transform-origin: 0 0; will-change: transform;
}
.dimo-draw-root .dimo-draw-canvas-dots circle {
  fill: var(--draw-canvas-dot);
}
.dimo-draw-root .dimo-draw-canvas-world { position: absolute; top: 0; left: 0; transform-origin: 0 0; will-change: transform; }
.dimo-draw-root .dimo-draw-canvas-empty {
  position: absolute; inset: 0; display: flex; flex-direction: column;
  align-items: center; justify-content: center; gap: 8px; pointer-events: none;
  color: var(--draw-text-muted); font-size: 12px; text-align: center; padding: 24px 72px;
}

/* Minimal Floating Top-Left HUD Pill */
.dimo-draw-root .dimo-draw-hud-tl {
  position: absolute; top: 14px; left: 14px; z-index: 20;
  display: flex; align-items: center; gap: 6px; pointer-events: none;
}
.dimo-draw-root .dimo-draw-hud-pill {
  pointer-events: auto; height: 30px; padding: 0 10px; border-radius: var(--draw-r-pill);
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  box-shadow: var(--draw-shadow-dock); display: inline-flex; align-items: center; gap: 6px;
  font-size: 11px; color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-hud-filter {
  border: none; background: transparent; color: var(--draw-text-muted);
  font-size: 11px; font-weight: 500; font-family: var(--draw-font-ui);
  padding: 2px 7px; border-radius: var(--draw-r-pill); cursor: pointer;
}
.dimo-draw-root .dimo-draw-hud-filter.active { background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg); }

/* Canvas Image Node (ZERO internal horizontal divider) */
.dimo-draw-root .dimo-draw-node {
  position: absolute; width: 316px; background: var(--draw-surface-card);
  border: 1px solid var(--draw-border-subtle); border-radius: var(--draw-r-container);
  box-shadow: var(--draw-shadow-node); overflow: hidden;
  display: flex; flex-direction: column; cursor: move;
  transition: box-shadow 140ms ease-out, border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-node:hover { border-color: var(--draw-border-strong); box-shadow: var(--draw-shadow-node-hover); }
.dimo-draw-root .dimo-draw-node.selected {
  border-color: var(--draw-ink-primary);
  box-shadow: 0 0 0 1.5px var(--draw-ink-primary), var(--draw-shadow-node-hover);
}
.dimo-draw-root .dimo-draw-node.highlight-pulse {
  border-color: var(--draw-status-info);
  box-shadow: 0 0 0 3px var(--draw-status-info-bg), var(--draw-shadow-node-hover);
}
.dimo-draw-root .dimo-draw-node.dragging { box-shadow: var(--draw-shadow-popover); z-index: 15; }
.dimo-draw-root .dimo-draw-node-media { position: relative; background: var(--draw-surface-frame); overflow: hidden; line-height: 0; }
.dimo-draw-root .dimo-draw-node-media img { width: 100%; height: auto; display: block; pointer-events: none; }
.dimo-draw-root .dimo-draw-node-check {
  position: absolute; top: 8px; left: 8px; width: 18px; height: 18px; border-radius: 5px;
  border: 1.5px solid rgba(255, 255, 255, 0.85); background: rgba(20, 20, 20, 0.45);
  color: #ffffff; display: flex; align-items: center; justify-content: center;
  cursor: pointer; padding: 0; opacity: 0; transition: opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-node:hover .dimo-draw-node-check,
.dimo-draw-root .dimo-draw-node.selected .dimo-draw-node-check,
.dimo-draw-root .dimo-draw-canvas.batch-mode .dimo-draw-node-check { opacity: 1; }
.dimo-draw-root .dimo-draw-node.selected .dimo-draw-node-check {
  background: var(--draw-ink-primary); border-color: var(--draw-ink-primary); color: var(--draw-ink-primary-fg);
}
.dimo-draw-root .dimo-draw-node-actions {
  position: absolute; top: 7px; right: 7px; display: flex; gap: 4px;
  opacity: 0; transition: opacity 140ms ease-out;
}
.dimo-draw-root .dimo-draw-node:hover .dimo-draw-node-actions { opacity: 1; }
.dimo-draw-root .dimo-draw-overlay-pill {
  height: 22px; padding: 0 7px; border-radius: 6px;
  border: 1px solid rgba(255, 255, 255, 0.22); background: rgba(18, 18, 18, 0.78);
  color: #ffffff; font-size: 10px; font-weight: 500; font-family: var(--draw-font-ui);
  cursor: pointer; display: inline-flex; align-items: center; gap: 3px; line-height: 1;
}
.dimo-draw-root .dimo-draw-overlay-pill-icon {
  width: 22px; padding: 0; justify-content: center;
}
.dimo-draw-root .dimo-draw-overlay-pill:hover { background: rgba(18, 18, 18, 0.94); }

/* Floating Bottom Capsule Dock */
.dimo-draw-root .dimo-draw-dock {
  position: absolute; bottom: 16px; left: 50%; transform: translateX(-50%); z-index: 25;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-pill); box-shadow: var(--draw-shadow-dock);
  padding: 4px 6px; display: flex; align-items: center; gap: 3px; max-width: calc(100% - 24px);
}
.dimo-draw-root .dimo-draw-dock-btn {
  height: 30px; padding: 0 9px; border-radius: var(--draw-r-pill); border: none;
  background: transparent; color: var(--draw-text-muted); font-size: 11px; font-weight: 500;
  font-family: var(--draw-font-ui); cursor: pointer; display: inline-flex; align-items: center;
  gap: 5px; white-space: nowrap; transition: background 140ms ease-out, color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-dock-btn:hover { background: var(--draw-surface-control-hover); color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-dock-btn.active { background: var(--draw-ink-primary); color: var(--draw-ink-primary-fg); }
.dimo-draw-root .dimo-draw-dock-btn-danger { color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-dock-btn-danger:hover { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-dock-icon { width: 30px; padding: 0; justify-content: center; }
.dimo-draw-root .dimo-draw-dock-sep { width: 1px; height: 16px; background: var(--draw-border-subtle); margin: 0 3px; flex-shrink: 0; }

/* Floating Before/After Compare Overlay */
.dimo-draw-root .dimo-draw-compare-float {
  position: absolute; top: 52px; left: 50%; transform: translateX(-50%);
  width: min(620px, calc(100% - 36px)); z-index: 28;
  background: var(--draw-surface-popover); border: 1px solid var(--draw-border-strong);
  border-radius: var(--draw-r-container); box-shadow: var(--draw-shadow-popover);
  padding: 10px; display: flex; flex-direction: column; gap: 8px;
}
.dimo-draw-root .dimo-draw-compare-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px; }
.dimo-draw-root .dimo-draw-compare-box {
  position: relative; width: 100%; aspect-ratio: 16 / 10; border-radius: 9px;
  overflow: hidden; background: var(--draw-surface-frame);
}
.dimo-draw-root .dimo-draw-compare-img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; display: block; }
.dimo-draw-root .dimo-draw-compare-after { position: absolute; inset: 0; }
.dimo-draw-root .dimo-draw-compare-line {
  position: absolute; top: 0; bottom: 0; width: 2px; background: #ffffff;
  box-shadow: 0 0 6px rgba(0, 0, 0, 0.55); pointer-events: none;
}
.dimo-draw-root .dimo-draw-compare-range { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; cursor: ew-resize; margin: 0; }

/* ==================== ANNOTATION OVERLAY ==================== */
.dimo-draw-root .dimo-draw-anno-overlay {
  position: absolute; inset: 0; background: var(--draw-canvas-bg); z-index: 35;
  display: flex; flex-direction: column;
}
.dimo-draw-root .dimo-draw-anno-topbar {
  height: 46px; padding: 0 14px; background: var(--draw-surface-page); flex-shrink: 0;
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
}
.dimo-draw-root .dimo-draw-anno-workspace { flex: 1; min-height: 0; display: flex; overflow: hidden; }
.dimo-draw-root .dimo-draw-anno-stage-wrap {
  flex: 1; min-width: 0; display: flex; align-items: center; justify-content: center;
  padding: 18px; position: relative; overflow: hidden;
}
.dimo-draw-root .dimo-draw-anno-stage {
  position: relative; max-width: 100%; max-height: 100%; border-radius: var(--draw-r-container);
  overflow: hidden; border: 1px solid var(--draw-border-strong); background: #111111;
  box-shadow: var(--draw-shadow-node); line-height: 0;
}
.dimo-draw-root .dimo-draw-anno-stage img {
  display: block; max-width: 100%; max-height: calc(100vh - 180px);
  width: auto; height: auto; pointer-events: none; user-select: none;
}
.dimo-draw-root .dimo-draw-anno-canvas { position: absolute; inset: 0; width: 100%; height: 100%; cursor: crosshair; touch-action: none; }
.dimo-draw-root .dimo-draw-anno-side {
  width: 268px; flex-shrink: 0; border-left: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-page); display: flex; flex-direction: column;
  padding: 12px; gap: 10px; min-height: 0;
}
.dimo-draw-root .dimo-draw-anno-list { flex: 1; min-height: 0; overflow-y: auto; display: flex; flex-direction: column; gap: 8px; }
.dimo-draw-root .dimo-draw-anno-card { background: var(--draw-surface-frame); border-radius: 10px; padding: 8px; display: flex; flex-direction: column; gap: 6px; }
.dimo-draw-root .dimo-draw-anno-card-head { display: flex; align-items: center; justify-content: space-between; font-size: 11px; color: var(--draw-text-muted); }
.dimo-draw-root .dimo-draw-anno-input {
  width: 100%; border: 1px solid var(--draw-border-subtle); border-radius: 7px;
  background: var(--draw-surface-raised); color: var(--draw-text-strong);
  font-size: 12px; padding: 5px 8px; outline: none; font-family: var(--draw-font-ui);
}
.dimo-draw-root .dimo-draw-anno-input:focus { border-color: var(--draw-border-strong); }

/* ==================== SUB-VIEWS: RECORDS / GALLERY / TEMPLATES / SKILLS ==================== */
.dimo-draw-root .dimo-draw-page-scroll { flex: 1; min-height: 0; overflow-y: auto; padding: 20px 24px; background: var(--draw-surface-page); }
.dimo-draw-root .dimo-draw-page-header { display: flex; align-items: center; justify-content: space-between; margin-bottom: 16px; gap: 12px; flex-wrap: wrap; }
.dimo-draw-root .dimo-draw-page-title { font-size: 16px; font-weight: 600; letter-spacing: -0.01em; color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-page-sub { font-size: 12px; color: var(--draw-text-muted); margin-top: 2px; }
.dimo-draw-root .dimo-draw-grid-3 { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 14px; }
.dimo-draw-root .dimo-draw-grid-4 { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; }
@media (max-width: 1060px) {
  .dimo-draw-root .dimo-draw-grid-4 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  .dimo-draw-root .dimo-draw-grid-3 { grid-template-columns: repeat(2, minmax(0, 1fr)); }
}

.dimo-draw-root .dimo-draw-surface-card {
  background: var(--draw-surface-card); border: 1px solid var(--draw-border-strong);
  border-radius: var(--draw-r-container); overflow: hidden;
  display: flex; flex-direction: column; transition: border-color 140ms ease-out, box-shadow 140ms ease-out;
}
.dimo-draw-root .dimo-draw-surface-card:hover {
  border-color: var(--draw-text-subtle);
  box-shadow: var(--draw-shadow-node);
}
.dimo-draw-root .dimo-draw-record-card.is-active {
  border-color: var(--draw-ink-primary);
}

/* Natural Aspect-Ratio Responsive Masonry Grid (Records, Gallery, Templates \u2014 Compact 210-250px columns at any viewport width) */
.dimo-draw-root .dimo-draw-masonry-grid {
  column-width: 210px;
  column-gap: 12px;
}
.dimo-draw-root .dimo-draw-masonry-grid.cols-3 {
  column-width: 230px;
  column-gap: 14px;
}
.dimo-draw-root .dimo-draw-media-tile {
  position: relative;
  break-inside: avoid;
  margin-bottom: 12px;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-frame);
  overflow: hidden;
  cursor: pointer;
  line-height: 0;
  transition: border-color 140ms ease-out, box-shadow 140ms ease-out;
}
.dimo-draw-root .dimo-draw-media-tile:hover {
  border-color: var(--draw-border-strong);
  box-shadow: var(--draw-shadow-node);
}
.dimo-draw-root .dimo-draw-media-tile img {
  width: 100%;
  height: auto;
  display: block;
}

/* Records Pure-Image Tile with Bottom Black Gradient Overlay + White Prompt Text */
.dimo-draw-root .dimo-draw-record-tile {
  position: relative;
  break-inside: avoid;
  margin-bottom: 14px;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-strong);
  background: var(--draw-surface-frame);
  overflow: hidden;
  cursor: pointer;
  line-height: 0;
  transition: border-color 140ms ease-out, box-shadow 140ms ease-out;
}
.dimo-draw-root .dimo-draw-record-tile:hover {
  border-color: var(--draw-text-subtle);
  box-shadow: var(--draw-shadow-node);
}
.dimo-draw-root .dimo-draw-record-tile.is-active {
  border: 1.5px solid var(--draw-ink-primary);
}
.dimo-draw-root .dimo-draw-record-img {
  width: 100%;
  height: auto;
  display: block;
}
.dimo-draw-root .dimo-draw-record-top-badges {
  position: absolute;
  top: 8px;
  left: 8px;
  display: flex;
  align-items: center;
  gap: 5px;
  z-index: 2;
}
.dimo-draw-root .dimo-draw-record-pill {
  height: 20px;
  padding: 0 7px;
  border-radius: 9999px;
  background: rgba(18, 18, 18, 0.72);
  color: #ffffff;
  font-size: 10px;
  font-weight: 500;
  line-height: 1;
  display: inline-flex;
  align-items: center;
}
.dimo-draw-root .dimo-draw-record-pill.is-active {
  background: var(--draw-ink-primary);
  color: var(--draw-ink-primary-fg);
}
.dimo-draw-root .dimo-draw-record-confirm-btn {
  height: 24px;
  padding: 0 8px;
  border-radius: 7px;
  border: 1px solid rgba(255, 255, 255, 0.22);
  background: rgba(18, 18, 18, 0.8);
  color: #ffffff;
  font-size: 11px;
  font-weight: 500;
  cursor: pointer;
  line-height: 1;
}
.dimo-draw-root .dimo-draw-record-confirm-btn.is-danger {
  background: rgba(220, 38, 38, 0.9);
  border-color: transparent;
}
.dimo-draw-root .dimo-draw-record-gradient {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  padding: 28px 12px 11px;
  background: linear-gradient(
    to top,
    rgba(0, 0, 0, 0.82) 0%,
    rgba(0, 0, 0, 0.48) 56%,
    rgba(0, 0, 0, 0) 100%
  );
  pointer-events: none;
}
.dimo-draw-root .dimo-draw-record-prompt {
  color: #ffffff;
  font-size: 12px;
  font-weight: 500;
  line-height: 1.45;
  text-shadow: 0 1px 2px rgba(0, 0, 0, 0.45);
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
  word-break: break-word;
}
.dimo-draw-root .dimo-draw-record-inline-input {
  pointer-events: auto;
  width: 100%;
  height: 28px;
  padding: 0 8px;
  border-radius: 7px;
  border: 1px solid rgba(255, 255, 255, 0.45);
  background: rgba(18, 18, 18, 0.78);
  color: #ffffff;
  font-size: 12px;
  font-weight: 500;
  line-height: 1.4;
}
.dimo-draw-root .dimo-draw-record-tile:hover .dimo-draw-media-icon-btn {
  opacity: 1;
}

/* Independent Skill Package Inspector & Multi-File Editor Page */
.dimo-draw-root .dimo-draw-skill-list-row:hover {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-skill-pkg-page {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--draw-surface-page);
  color: var(--draw-text-strong);
  overflow: hidden;
}
.dimo-draw-root .dimo-draw-skill-pkg-header {
  padding: 12px 20px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  border-bottom: 1px solid var(--draw-border-subtle);
  flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-skill-pkg-head-left {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-skill-pkg-root {
  font-size: 11px;
  color: var(--draw-text-subtle);
  max-width: 300px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-skill-pkg-body {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
}
.dimo-draw-root .dimo-draw-skill-pkg-tree {
  width: 248px;
  flex-shrink: 0;
  border-right: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-frame);
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.dimo-draw-root .dimo-draw-skill-pkg-tree-head {
  padding: 10px 12px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 11px;
  font-weight: 600;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-skill-pkg-newfile {
  padding: 0 10px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-list {
  flex: 1;
  overflow-y: auto;
  padding: 0 8px 12px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row {
  padding: 6px 8px;
  border-radius: 8px;
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  transition: background 120ms ease-out;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row:hover {
  background: var(--draw-surface-control);
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row.active {
  background: var(--draw-surface-raised);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
}
.dimo-draw-root .dimo-draw-skill-pkg-file-meta {
  min-width: 0;
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-path {
  font-size: 12px;
  color: var(--draw-text-strong);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-size {
  font-size: 10px;
  color: var(--draw-text-subtle);
}
.dimo-draw-root .dimo-draw-skill-pkg-file-actions {
  opacity: 0;
  flex-shrink: 0;
  transition: opacity 120ms ease-out;
}
.dimo-draw-root .dimo-draw-skill-pkg-file-row:hover .dimo-draw-skill-pkg-file-actions,
.dimo-draw-root .dimo-draw-skill-pkg-file-row.active .dimo-draw-skill-pkg-file-actions {
  opacity: 1;
}
.dimo-draw-root .dimo-draw-skill-pkg-editor-pane {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--draw-surface-page);
}
.dimo-draw-root .dimo-draw-skill-pkg-editor-bar {
  height: 38px;
  padding: 0 16px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  border-bottom: 1px solid var(--draw-border-subtle);
  flex-shrink: 0;
}
.dimo-draw-root .dimo-draw-skill-pkg-textarea {
  flex: 1;
  width: 100%;
  min-height: 0;
  padding: 16px 20px;
  border: none !important;
  outline: none !important;
  resize: none;
  background: transparent;
  color: var(--draw-text-strong);
  font-size: 13px;
  line-height: 1.65;
  tab-size: 2;
}
.dimo-draw-root .dimo-draw-skill-pkg-binary {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-skill-pkg-binary img {
  max-width: 100%;
  max-height: 100%;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-subtle);
}
.dimo-draw-root .dimo-draw-skill-pkg-empty {
  padding: 20px 14px;
  font-size: 12px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-media-tile-placeholder {
  width: 100%;
  height: 100%;
  background: var(--draw-surface-frame);
}
.dimo-draw-root .dimo-draw-media-tile-icons {
  position: absolute;
  top: 8px;
  right: 8px;
  display: flex;
  align-items: center;
  gap: 5px;
}
.dimo-draw-root .dimo-draw-media-icon-btn {
  width: 26px;
  height: 26px;
  padding: 0;
  border-radius: 8px;
  border: 1px solid rgba(255, 255, 255, 0.22);
  background: rgba(18, 18, 18, 0.72);
  color: #ffffff;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  opacity: 0;
  transition: opacity 130ms ease-out, background 130ms ease-out;
}
.dimo-draw-root .dimo-draw-media-tile:hover .dimo-draw-media-icon-btn,
.dimo-draw-root .dimo-draw-media-icon-btn.is-pinned {
  opacity: 1;
}
.dimo-draw-root .dimo-draw-media-icon-btn.is-pinned {
  color: #f2ae49;
}
.dimo-draw-root .dimo-draw-media-icon-btn:hover {
  background: rgba(18, 18, 18, 0.92);
}
.dimo-draw-root .dimo-draw-gallery-empty {
  padding: 44px 20px;
  border-radius: var(--draw-r-container);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-card);
  text-align: center;
  color: var(--draw-text-muted);
  font-size: 13px;
}
.dimo-draw-root .dimo-draw-prompt-preview-box {
  padding: 11px 12px;
  border-radius: var(--draw-r-control);
  background: var(--draw-surface-frame);
  border: 1px solid var(--draw-border-subtle);
  font-size: 12px;
  line-height: 1.6;
  color: var(--draw-text-strong);
  white-space: pre-wrap;
  word-break: break-word;
  user-select: text;
}
.dimo-draw-root .dimo-draw-mosaic { height: 124px; display: grid; grid-template-columns: 1.4fr 1fr; gap: 2px; background: var(--draw-surface-frame); }
.dimo-draw-root .dimo-draw-mosaic-right { display: grid; grid-template-rows: 1fr 1fr; gap: 2px; }
.dimo-draw-root .dimo-draw-mosaic-cell { overflow: hidden; background: var(--draw-surface-frame); }
.dimo-draw-root .dimo-draw-mosaic-cell img { width: 100%; height: 100%; object-fit: cover; display: block; }
.dimo-draw-root .dimo-draw-card-body { padding: 12px; display: flex; flex-direction: column; gap: 6px; flex: 1; }
.dimo-draw-root .dimo-draw-card-title-row { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
.dimo-draw-root .dimo-draw-card-title { font-size: 13px; font-weight: 600; color: var(--draw-text-strong); }
.dimo-draw-root .dimo-draw-card-desc { font-size: 12px; color: var(--draw-text-muted); line-height: 1.45; }
.dimo-draw-root .dimo-draw-card-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 5px; margin-top: auto; padding-top: 4px; }
.dimo-draw-root .dimo-draw-hint-bar {
  padding: 8px 12px; background: var(--draw-surface-frame); border-radius: var(--draw-r-control);
  font-size: 12px; color: var(--draw-text-muted); margin-bottom: 14px;
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
}

/* Inset Grouped Lists (Skills View) */
.dimo-draw-root .dimo-draw-inset-group {
  background: var(--draw-settings-card-bg); border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container); overflow: hidden;
}
.dimo-draw-root .dimo-draw-inset-row {
  padding: 13px 16px; display: flex; align-items: flex-start; justify-content: space-between;
  gap: 16px; position: relative;
}
.dimo-draw-root .dimo-draw-inset-row + .dimo-draw-inset-row::before {
  content: ""; position: absolute; top: 0; left: 16px; right: 16px; height: 1px;
  background: var(--draw-settings-divider);
}
.dimo-draw-root .dimo-draw-skill-rule-box {
  margin-top: 7px; padding: 7px 10px; border-left: 2px solid var(--draw-border-strong);
  background: var(--draw-surface-raised); border-radius: 0 6px 6px 0;
  font-family: var(--draw-font-mono); font-size: 11px; color: var(--draw-text-muted);
  line-height: 1.5; white-space: pre-wrap;
}

/* ==================== DIMO NATIVE SETTINGS PAGE SPEC (WHITE PAGE, GRAY CARDS, 16PX-INSET HAIRLINES) ==================== */
.dimo-draw-root .dimo-draw-settings-shell {
  flex: 1;
  width: 100%;
  min-width: 0;
  min-height: 100%;
  overflow-y: auto;
  background: var(--draw-settings-page-bg);
  color: var(--draw-text-strong);
  padding: 24px 28px 36px;
}
.dimo-draw-root .dimo-draw-settings-shell.is-embedded {
  padding: 24px 28px 40px;
}
.dimo-draw-root .dimo-draw-settings-shell .settings-content {
  width: min(100%, 860px);
  margin: 0 auto;
  display: flex;
  flex-direction: column;
  gap: 0;
}
.dimo-draw-root .dimo-draw-settings-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
  margin-bottom: 20px;
}
.dimo-draw-root .dimo-draw-settings-header h2 {
  margin: 0;
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
  letter-spacing: -0.01em;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-header p {
  margin: 4px 0 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 1.5;
  color: var(--draw-text-muted);
  max-width: 640px;
}
.dimo-draw-root .dimo-draw-settings-shell .settings-sections {
  display: flex;
  flex-direction: column;
  gap: 22px;
}
.dimo-draw-root .dimo-draw-settings-shell .settings-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.dimo-draw-root .dimo-draw-section-head {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  padding: 0 2px;
}
.dimo-draw-root .dimo-draw-section-head h3 {
  margin: 0;
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.43;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-section-head p {
  margin: 2px 0 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 1.5;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-settings-card {
  background: var(--draw-settings-card-bg);
  border: 1px solid var(--draw-border-subtle);
  border-radius: var(--draw-r-container);
  box-shadow: none;
  overflow: hidden;
}
.dimo-draw-root .dimo-draw-settings-item {
  padding: 13px 16px;
  position: relative;
}
.dimo-draw-root .dimo-draw-settings-item + .dimo-draw-settings-item::before {
  content: "";
  position: absolute;
  top: 0;
  left: 16px;
  right: 16px;
  height: 1px;
  background: var(--draw-settings-divider);
}
.dimo-draw-root .dimo-draw-settings-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-settings-copy {
  flex: 1 1 260px;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-settings-label {
  font-size: 13px;
  font-weight: 400;
  line-height: 1.45;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-desc {
  font-size: 12px;
  font-weight: 400;
  line-height: 1.5;
  color: var(--draw-text-muted);
  margin-top: 2px;
  word-break: break-word;
}
.dimo-draw-root .dimo-draw-settings-select,
.dimo-draw-root .dimo-draw-settings-input {
  height: 32px;
  min-width: 196px;
  padding: 0 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  font-family: var(--draw-font-ui);
  font-size: 12px;
  transition: border-color 140ms ease-out;
}
.dimo-draw-root .dimo-draw-settings-select {
  width: 240px;
  max-width: 100%;
  cursor: pointer;
}
.dimo-draw-root .dimo-draw-settings-select:focus,
.dimo-draw-root .dimo-draw-settings-input:focus,
.dimo-draw-root .dimo-draw-settings-textarea:focus {
  border-color: var(--draw-border-strong);
}
.dimo-draw-root .dimo-draw-settings-textarea {
  width: 100%;
  padding: 8px 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  font-size: 12px;
  line-height: 1.5;
  resize: vertical;
}
.dimo-draw-root .dimo-draw-settings-nested {
  margin-top: 12px;
  padding-left: 14px;
  border-left: 2px solid var(--draw-border-strong);
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.dimo-draw-root .dimo-draw-provider-title-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-provider-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-preset-panel {
  padding: 12px;
}
.dimo-draw-root .dimo-draw-preset-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: 8px;
}
.dimo-draw-root .dimo-draw-preset-tile {
  padding: 10px 12px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  color: var(--draw-text-strong);
  text-align: left;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 5px;
  transition: border-color 140ms ease-out, background 140ms ease-out;
}
.dimo-draw-root .dimo-draw-preset-tile:hover {
  border-color: var(--draw-border-strong);
  background: var(--draw-surface-raised-hover);
}
.dimo-draw-root .dimo-draw-preset-tile-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-preset-tile-name {
  font-size: 12px;
  font-weight: 600;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-preset-tile-desc {
  font-size: 11px;
  color: var(--draw-text-muted);
  line-height: 1.45;
}
.dimo-draw-root .dimo-draw-form-grid-2 {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}
@media (max-width: 640px) {
  .dimo-draw-root .dimo-draw-form-grid-2 {
    grid-template-columns: 1fr;
  }
}
.dimo-draw-root .dimo-draw-form-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-form-field > span {
  font-size: 11px;
  font-weight: 500;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-form-field .dimo-draw-settings-input {
  width: 100%;
  min-width: 0;
}
.dimo-draw-root .dimo-draw-model-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.dimo-draw-root .dimo-draw-model-row {
  padding: 8px 10px;
  border-radius: var(--draw-r-control);
  border: 1px solid var(--draw-border-subtle);
  background: var(--draw-surface-raised);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-model-caps {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}
.dimo-draw-root .dimo-draw-custom-model-box {
  padding: 10px 12px;
  border-radius: var(--draw-r-control);
  border: 1px dashed var(--draw-border-strong);
  background: var(--draw-surface-raised);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.dimo-draw-root .dimo-draw-cap-checks {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  font-size: 11px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-cap-check {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  cursor: pointer;
}
.dimo-draw-root .dimo-draw-range-control {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 200px;
}
.dimo-draw-root .dimo-draw-range-val {
  min-width: 20px;
  text-align: right;
  font-size: 12px;
  font-weight: 500;
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-banner {
  padding: 10px 14px;
  border-radius: var(--draw-r-control);
  font-size: 12px;
  line-height: 1.5;
  margin-bottom: 14px;
}
.dimo-draw-root .dimo-draw-settings-banner.is-ok {
  background: var(--draw-status-success-bg);
  color: var(--draw-status-success-text);
}
.dimo-draw-root .dimo-draw-settings-banner.is-warn {
  background: var(--draw-status-warning-bg);
  color: var(--draw-text-strong);
}
.dimo-draw-root .dimo-draw-settings-banner.is-error {
  background: var(--draw-status-danger-bg);
  color: var(--draw-status-danger);
}
.dimo-draw-root .dimo-draw-settings-issue-list {
  margin: 0;
  padding-left: 16px;
}
.dimo-draw-root .dimo-draw-settings-empty {
  padding: 28px 18px;
  text-align: center;
  font-size: 12px;
  color: var(--draw-text-muted);
}
.dimo-draw-root .dimo-draw-settings-loading {
  padding: 36px 0;
  font-size: 13px;
  color: var(--draw-text-muted);
}

/* ==================== CONTEXT MENU & TOAST ==================== */
.dimo-draw-root .dimo-draw-ctx-menu {
  position: fixed; width: 214px; background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-subtle); border-radius: var(--draw-r-container);
  box-shadow: var(--draw-shadow-popover); padding: 5px; z-index: 95;
  display: flex; flex-direction: column; gap: 2px;
}
.dimo-draw-root .dimo-draw-ctx-item {
  height: 30px; padding: 0 9px; border: none; background: transparent;
  color: var(--draw-text-strong); font-size: 12px; font-family: var(--draw-font-ui);
  border-radius: 7px; cursor: pointer; display: flex; align-items: center; gap: 8px; text-align: left;
}
.dimo-draw-root .dimo-draw-ctx-item:hover { background: var(--draw-surface-control); }
.dimo-draw-root .dimo-draw-ctx-item-danger { color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-ctx-item-danger:hover { background: var(--draw-status-danger-bg); color: var(--draw-status-danger); }
.dimo-draw-root .dimo-draw-ctx-sep { height: 1px; background: var(--draw-border-subtle); margin: 3px 6px; }
.dimo-draw-root .dimo-draw-toast {
  position: absolute; bottom: 64px; right: 18px; background: var(--draw-surface-popover);
  border: 1px solid var(--draw-border-strong); border-radius: var(--draw-r-control);
  box-shadow: var(--draw-shadow-popover); padding: 9px 13px; font-size: 12px;
  color: var(--draw-text-strong); display: flex; align-items: center; gap: 8px;
  z-index: 100; pointer-events: none;
}

@media (prefers-reduced-motion: reduce) {
  .dimo-draw-root *, .dimo-draw-root *::before, .dimo-draw-root *::after {
    transition-duration: 0.01ms !important;
    animation-duration: 0.01ms !important;
  }
}
`;

// plugins/draw/runtime/app.tsx
import { jsx as jsx14 } from "react/jsx-runtime";
function createDrawKanbanView(ctx) {
  return function DrawKanbanView() {
    return /* @__PURE__ */ jsx14(DrawRoot, { ctx, initialTab: "studio" });
  };
}
function createDrawSettingsView(ctx) {
  return function DrawSettingsView() {
    const invoke = (handler, input) => ctx.worker.invoke(handler, input ?? {});
    return /* @__PURE__ */ jsx14("div", { className: "dimo-draw-root dimo-draw-standalone-settings", children: /* @__PURE__ */ jsx14(
      SettingsPage,
      {
        invoke,
        embedded: false,
        onSaved: (savedConfig) => {
          if (typeof window !== "undefined") {
            window.dispatchEvent(new CustomEvent("dimo-draw:config-updated", { detail: savedConfig }));
          }
        }
      }
    ) });
  };
}
var app_default = defineDimoPlugin({
  id: "dimo.draw",
  activate(ctx) {
    ctx.effect(() => {
      if (typeof document === "undefined" || !document.head) {
        return void 0;
      }
      let styleEl = document.getElementById(DRAW_PLUGIN_STYLE_ID);
      const created = !styleEl;
      if (!styleEl) {
        styleEl = document.createElement("style");
        styleEl.id = DRAW_PLUGIN_STYLE_ID;
        document.head.appendChild(styleEl);
      }
      styleEl.textContent = DRAW_PLUGIN_CSS;
      return () => {
        if (created && styleEl && styleEl.parentNode) {
          styleEl.remove();
        }
      };
    });
    const DrawKanbanView = createDrawKanbanView(ctx);
    const DrawSettingsView = createDrawSettingsView(ctx);
    const appTitle = tDraw("appName");
    ctx.ui.registerKanbanView({
      id: "draw-studio",
      title: appTitle,
      icon: "sparkles",
      hidesBottomDock: true,
      order: 40,
      component: DrawKanbanView
    });
    ctx.ui.registerSettingsPage({
      id: "draw-settings",
      title: appTitle,
      icon: "settings",
      component: DrawSettingsView
    });
    ctx.ui.registerCommand({
      id: "dimo.draw.open",
      title: tDraw("openStudioCmd"),
      category: appTitle,
      icon: "sparkles",
      handler: () => {
        ctx.events.emit("draw:open");
        if (typeof window !== "undefined") {
          window.dispatchEvent(new CustomEvent("dimo-draw:command", { detail: { type: "open" } }));
        }
      }
    });
    ctx.ui.registerCommand({
      id: "dimo.draw.new-record",
      title: tDraw("newRecordCmd"),
      category: appTitle,
      icon: "layers",
      handler: () => {
        ctx.events.emit("draw:new-record");
        if (typeof window !== "undefined") {
          window.dispatchEvent(new CustomEvent("dimo-draw:command", { detail: { type: "new-record" } }));
        }
      }
    });
  }
});
export {
  app_default as default
};
