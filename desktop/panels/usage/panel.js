// What this session used, against its limits.
const { tokens, context, used, limits } = session;

const count = (number) => String(number).replace(/\B(?=(\d{3})+$)/g, ",");
const money = (dollars) => "$" + dollars.toFixed(dollars > 0 && dollars < 0.01 ? 4 : 2);
const percent = (part, all) => (all ? Math.round((part / all) * 100) : 0) + "%";

const lines = [
  { title: "Tokens" },
  { row: ["Input", count(tokens.input)] },
  { row: ["from the cache", percent(tokens.cached, tokens.input)] },
  { row: ["Output", count(tokens.output)] },
];

if (context.limit) {
  lines.push(
    { title: "Context" },
    { row: [`${count(context.used)} of ${count(context.limit)}`, percent(context.used, context.limit)] },
    { bar: context.used / context.limit },
  );
}

const against = (name, show, part, most) => {
  if (most) {
    lines.push({ row: [name, `${show(part)} of ${show(most)}`] }, { bar: part / most });
  }
};

lines.push({ title: "Your limits" });
against("Money", money, used.spend_usd, limits.spend_usd);
against("Tokens", count, used.tokens, limits.tokens);
against("Requests", count, used.requests, limits.requests);
if (Object.keys(limits).length === 0) {
  // Skel knows no prices, so it counts money only with those of the profile.
  const spent = used.spend_usd === undefined ? "" : `${money(used.spend_usd)} so far. `;
  lines.push({ text: `${spent}None is set. The profile can set max_spend and others under [skel].` });
}

return lines;
