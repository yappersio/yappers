package io.yappers.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AppIconAliasesTest {
  @Test fun everyLookHasOneDistinctAlias() {
    val looks = listOf(
      "sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark",
      "horizon-dark", "pixel-light", "pixel-dark", "relay-dark", "terminal-dark",
    )
    val aliases = looks.map(AppIconAliases::aliasFor)
    assertEquals(10, aliases.toSet().size)
    aliases.forEach { assertTrue(AppIconAliases.ALL.contains(it)) }
  }

  @Test fun absentOrUnknownLookUsesTheDefault() {
    assertEquals(AppIconAliases.DEFAULT, AppIconAliases.aliasFor(null))
    assertEquals(AppIconAliases.DEFAULT, AppIconAliases.aliasFor(""))
    assertEquals(AppIconAliases.DEFAULT, AppIconAliases.aliasFor("not-a-look"))
  }

  @Test fun thePlanEnablesExactlyTheChosenAliasAndStartsWithIt() {
    for (look in listOf(null, "sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark",
        "horizon-dark", "pixel-light", "pixel-dark", "relay-dark", "terminal-dark")) {
      val plan = AppIconAliases.plan(look)
      assertEquals(AppIconAliases.ALL.size, plan.size)
      assertEquals(AppIconAliases.aliasFor(look), plan.first().first)
      assertTrue(plan.first().second)
      assertEquals(1, plan.count { it.second })
      assertEquals(AppIconAliases.ALL.toSet(), plan.map { it.first }.toSet())
    }
  }
}
