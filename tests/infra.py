"""Local assertions against compiled ARM. Never calls Azure."""

import json
from pathlib import Path
import shutil
import subprocess
import unittest



class Infrastructure(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        bicep = shutil.which("bicep") or Path.home() / ".azure/bin/bicep"
        result = subprocess.run(
            [bicep, "build", "infra/worker.bicep", "--stdout"],
            check=True,
            capture_output=True,
            text=True,
        )
        compiled = json.loads(result.stdout)
        cls.resources = compiled["resources"]
        cls.params = compiled["parameters"]
        cls.vm = cls.one("virtualMachines")
        cls.guest = Path("infra/cloud-init.yaml").read_text()

    @classmethod
    def one(cls, kind):
        (item,) = [r for r in cls.resources if r["type"].endswith("/" + kind)]
        return item

    def test_vm_boundary(self):
        self.assertNotIn("identity", self.vm)
        props = self.vm["properties"]
        self.assertEqual(props["hardwareProfile"]["vmSize"], "[parameters('size')]")
        self.assertEqual(self.params["size"]["defaultValue"], "Standard_D8s_v5")
        self.assertTrue(
            props["osProfile"]["linuxConfiguration"]["disablePasswordAuthentication"]
        )
        self.assertEqual(
            props["securityProfile"]["uefiSettings"],
            {"secureBootEnabled": True, "vTpmEnabled": True},
        )
        self.assertIn("sudo: null", self.guest)
        self.assertIn("AllowAgentForwarding no", self.guest)
        self.assertIn("__WORKER_KEY__", self.guest)
        for name in ["ANTHROPIC_API_KEY", "AWS_SECRET_ACCESS_KEY", "GH_TOKEN"]:
            self.assertNotIn(name, self.guest)

    def test_inbound(self):
        rules = self.one("networkSecurityGroups")["properties"]["securityRules"]
        inbound = sorted(
            [
                r["properties"]
                for r in rules
                if r["properties"]["direction"] == "Inbound"
            ],
            key=lambda r: r["priority"],
        )
        (deny,) = inbound
        self.assertEqual(
            (deny["access"], deny["sourceAddressPrefix"], deny["destinationPortRange"]),
            ("Deny", "*", "*"),
        )

    def test_stop(self):
        stop = self.one("schedules")["properties"]
        self.assertEqual(stop["status"], "Enabled")
        self.assertEqual(stop["taskType"], "ComputeVmShutdownTask")
        self.assertIn("virtualMachines", stop["targetResourceId"])
        self.assertEqual(stop["timeZoneId"], "UTC")


class SandboxTemplate(unittest.TestCase):
    def test_relay(self):
        bicep = shutil.which("bicep") or Path.home() / ".azure/bin/bicep"
        template = json.loads(
            subprocess.check_output([bicep, "build", "infra/sandbox.bicep", "--stdout"])
        )
        resources = {r["type"]: r for r in template["resources"]}
        connection = resources["Microsoft.Relay/namespaces/hybridConnections"]
        self.assertIs(connection["properties"]["requiresClientAuthorization"], True)
        self.assertEqual(
            resources["Microsoft.Relay/namespaces"]["properties"]["minimumTlsVersion"],
            "1.2",
        )
        worker = resources["Microsoft.Resources/deployments"]["properties"]["template"][
            "resources"
        ]
        (vm,) = [r for r in worker if r["type"].endswith("/virtualMachines")]
        self.assertEqual(vm["name"], "[parameters('name')]")
        (schedule,) = [r for r in worker if r["type"].endswith("/schedules")]
        self.assertEqual(schedule["condition"], "[not(empty(parameters('stopUtc')))]")
