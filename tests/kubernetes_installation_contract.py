"""Apply the generated installation foundation to a disposable real API server."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time
import traceback
from uuid import UUID, uuid4

from cluster_installer_roles import verify_operator_service
from kubernetes_bundle import run_wizard
from kubernetes_gvisor_stage import KindFixture, call, digest_file


REPO = Path(__file__).resolve().parents[1]
ADMIN = '/etc/kubernetes/admin.conf'
OPERATOR = '/usr/local/bin/goldenhoop-foundation-contract'
SCOPE = '/run/goldenhoop-foundation-scope.json'
POOL_LABEL = 'goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool'
PINNED_FIXTURE_IMAGE = 'registry.invalid/goldenhoop/manifest-only@sha256:' + 'a'*64


def resource(version, kind, name, *, namespace=None, **rest):
    metadata = {'name': name}
    if namespace is not None:
        metadata['namespace'] = namespace
    return {'apiVersion': version, 'kind': kind, 'metadata': metadata, **rest}


def serialized(value):
    return json.dumps(value, sort_keys=True).encode()


class Contract:
    def __init__(self, cluster, operator, report):
        self.cluster, self.operator, self.report = cluster, operator, report
        self.context = None

    def kubectl_result(self, *parts, data=None):
        return subprocess.run(['kubectl', '--kubeconfig', str(self.cluster.kubeconfig),
                               '--context', self.cluster.context, *parts],
                              input=data, capture_output=True, timeout=30)

    def observe(self, *parts):
        return json.loads(self.cluster.kubectl('get', *parts, '-o', 'json'))

    def apply(self, manifest):
        self.cluster.kubectl('apply', '--server-side', '--field-manager=goldenhoop-foundation-fixture',
                             '-f', '-', data=serialized(manifest), timeout=45)

    def namespace(self, name, enforcement='restricted'):
        manifest = resource('v1', 'Namespace', name)
        manifest['metadata']['labels'] = {'pod-security.kubernetes.io/enforce': enforcement}
        self.apply(manifest)
        return self.observe('namespace', name)['metadata']['uid']

    def runtime(self, name, handler):
        self.apply(resource('node.k8s.io/v1', 'RuntimeClass', name, handler=handler))
        return self.observe('runtimeclass', name)['metadata']['uid']

    def render(self, profile, info, *, refused=None):
        self.cluster.on_node('sh', '-ec', 'umask 077; cat > "$1"', 'fixture', SCOPE, data=serialized(info))
        result = subprocess.run(['docker', 'exec', self.cluster.node, OPERATOR, 'installation-manifests',
                                 '--profile', profile, '--scope', SCOPE, '--kubeconfig', ADMIN,
                                 '--context', self.context], capture_output=True, timeout=45)
        if refused:
            assert result.returncode and not result.stdout and refused in result.stderr.decode(errors='replace'), result.stderr
            return None
        assert result.returncode == 0, result.stderr.decode(errors='replace')
        value = json.loads(result.stdout)
        assert value['kind']=='List' and value['apiVersion']=='v1'
        assert not any(item['kind']=='Secret' for item in value['items'])
        return value

    def observe_manifest(self, manifest):
        value = json.loads(self.cluster.kubectl('get','-f','-','-o','json',data=serialized(manifest),timeout=45))
        found = {f"{item['kind']}/{item['metadata']['name']}":item['metadata']['uid'] for item in value['items']}
        assert len(found)==len(manifest['items'])
        return found

    def can(self, namespace, username, verb, access, allow):
        identity = f'system:serviceaccount:{namespace}:{username}'
        target = ['pods','--subresource=binding'] if access=='pods/binding' else [access]
        result = self.kubectl_result('auth','can-i',verb,*target,'--as',identity,'-n',namespace)
        assert (result.returncode,result.stdout.strip()) == ((0,b'yes') if allow else (1,b'no')), (
            username, verb, access, result.stderr.decode(errors='replace'), result.stdout)

    def pod_creates_refused(self, namespace, policy, installation, operator):
        pod = resource('v1','Pod','ungated-installation-check',namespace=namespace,spec={
            'automountServiceAccountToken':False, 'restartPolicy':'Never',
            'securityContext':{'runAsNonRoot':True,'runAsUser':1000,'seccompProfile':{'type':'RuntimeDefault'}},
            'containers':[{'name':'fixture','image':PINNED_FIXTURE_IMAGE,'securityContext':{
                'allowPrivilegeEscalation':False,'capabilities':{'drop':['ALL']}}}],
        })
        def refused(actor, message):
            until=time.monotonic()+15
            while time.monotonic()<until:
                answer=self.kubectl_result('create','--dry-run=server',*actor,'-f','-',data=serialized(pod))
                error=answer.stderr.decode(errors='replace')
                if answer.returncode and policy in error and message in error:
                    return
                time.sleep(.15)
            raise AssertionError(f'the installed admission did not report {message!r}')
        refused((), 'dedicated GoldenHoop namespace accepts Pods only from its operator')
        pod['metadata']['labels']={'goldenhoop.io/installation':installation}
        identity=f'system:serviceaccount:{namespace}:{operator}'
        refused(('--as',identity), 'reservation must remain unbound with its scheduling gate')

    def pod(self):
        namespace='gh-install-pods'
        instance=str(uuid4())
        uid=self.namespace(namespace,'baseline')
        gvisor=self.runtime('gh-installed-gvisor','runsc-loopback')
        kata=self.runtime('gh-installed-kata','kata-qemu-runtime-rs')
        storage='gh-install-test-storage'
        csi='installation-fixture.csi.invalid'
        self.apply(resource('storage.k8s.io/v1','StorageClass',storage,provisioner=csi,reclaimPolicy='Delete'))
        self.apply(resource('storage.k8s.io/v1','CSIDriver',csi,spec={'attachRequired':False}))
        scope=dict(namespace=namespace,namespaceUid=uid,installationId=instance,
                   runtimeClasses={'gh-installed-gvisor':gvisor,'gh-installed-kata':kata},
                   gvisorLoopback=dict(runtimeClass='gh-installed-gvisor',guardImage=PINNED_FIXTURE_IMAGE),
                   kataDetached=dict(runtimeClass='gh-installed-kata',guardImage=PINNED_FIXTURE_IMAGE),
                   agentImage=PINNED_FIXTURE_IMAGE,
                   managedVolumes=dict(namespace=namespace,namespaceUid=uid,installationId=instance,
                       storageClass=storage,storageClassUid=self.observe('storageclass',storage)['metadata']['uid'],
                       provisioner=csi,mountDriverUid=self.observe('csidriver',csi)['metadata']['uid']))
        for incompatible in ('restricted','privileged'):
            assert self.namespace(namespace,incompatible)==uid
            self.render('pod',scope,refused='baseline Pod Security label')
        assert self.namespace(namespace,'baseline')==uid
        restricted_scope=dict(scope, namespace='gh-install-restricted', installationId=str(uuid4()))
        restricted_scope['namespaceUid']=self.namespace(restricted_scope['namespace'])
        del restricted_scope['agentImage'],restricted_scope['managedVolumes']
        self.render('pod',scope,refused='podallocations.goldenhoop')
        crd=json.loads(self.cluster.on_node(OPERATOR,'crd'))
        self.apply(crd)
        self.cluster.kubectl('wait','--for=condition=Established','--timeout=30s',
                             'crd/'+crd['metadata']['name'],timeout=36)
        self.render('pod',restricted_scope)
        assert self.namespace(restricted_scope['namespace'],'baseline')==restricted_scope['namespaceUid']
        self.render('pod',restricted_scope,refused='restricted Pod Security label')
        different_namespace_uid=str(uuid4())
        self.render('pod',{**scope,'namespaceUid':different_namespace_uid,
                    'managedVolumes':{**scope['managedVolumes'],'namespaceUid':different_namespace_uid}},
                    refused='namespace gh-install-pods UID')
        self.render('pod',{**scope,'runtimeClasses':{**scope['runtimeClasses'],'gh-installed-kata':str(uuid4())}},
                    refused='RuntimeClass gh-installed-kata UID')
        self.render('pod',{**scope,'managedVolumes':{**scope['managedVolumes'],'mountDriverUid':str(uuid4())}},
                    refused='storage class/CSI identity')
        manifest=self.render('pod',scope)
        self.apply(manifest)
        before=self.observe_manifest(manifest)
        assert self.render('pod',scope)==manifest
        self.apply(manifest)
        assert self.observe_manifest(manifest)==before
        names={item['metadata']['name'] for item in manifest['items'] if item['kind']=='ServiceAccount'}
        def account(prefix):
            name,=[item for item in names if item.startswith(prefix)]
            return name
        operator=account('goldenhoop-reservations-')
        worker=account('goldenhoop-control-')
        reader=account('goldenhoop-node-reader-')
        assert len(names)==4
        volume_writer,=names-{operator,worker,reader}
        for username,verb,target,allow in (
            (operator,'create','pods',True),(operator,'patch','pods',True),
            (operator,'get','secrets',False),(operator,'create','pods/binding',False),
            (worker,'create','podallocations',True),(worker,'create','pods',False),
            (reader,'get','pods',True),(reader,'patch','pods',False),
            (reader,'get','runtimeclasses/gh-installed-gvisor',True),
            (reader,'get','namespaces/default',False),
            (volume_writer,'create','persistentvolumeclaims',True),(volume_writer,'create','pods',False),
        ):
            self.can(namespace,username,verb,target,allow)
        policy='goldenhoop-reservation-gate-'+instance.replace('-','')
        assert 'ValidatingAdmissionPolicy/'+policy in before
        self.pod_creates_refused(namespace,policy,instance,operator)
        extra=resource('networking.k8s.io/v1','NetworkPolicy','unrelated-boundary',namespace=namespace,
                       spec={'podSelector':{},'policyTypes':['Egress']})
        self.apply(extra)
        self.render('pod',scope,refused='unexpected network policies')
        self.cluster.kubectl('-n',namespace,'delete','networkpolicy','unrelated-boundary','--wait=true')
        assert self.observe_manifest(manifest)==before
        return dict(objects=before,namespace_uid=uid,runtime_classes=scope['runtimeClasses'],
                    exact_reapply=True,stale_namespace_class_and_csi_refused=True,missing_crd_refused=True,
                    scoped_identities_enforced=True,ungated_pod_refused_by_admission=True,extra_policy_refused=True,
                    incompatible_pod_security_refused=True,unrelated_pod_writer_refused=True)

    def firecracker(self):
        namespace='gh-install-firecracker'
        uid=self.namespace(namespace)
        node=self.cluster.node
        node_uid=self.observe('node',node)['metadata']['uid']
        self.cluster.kubectl('label','node',node,POOL_LABEL+'=fixture')
        scope=dict(namespace=namespace,namespaceUid=uid,installation=str(uuid4()),pool='fixture',
                   reservationImage=PINNED_FIXTURE_IMAGE,eligibleNodes={node:node_uid})
        self.render('firecracker',{**scope,'eligibleNodes':{node:str(uuid4())}},refused='pool label or Node')
        self.render('firecracker',{**scope,'pool':'other'},refused='pool label or Node')
        manifest=self.render('firecracker',scope)
        self.apply(manifest)
        found=self.observe_manifest(manifest)
        assert self.render('firecracker',scope)==manifest
        self.apply(manifest)
        assert self.observe_manifest(manifest)==found
        writer='goldenhoop-vm-writer-'+scope['installation'].replace('-','')
        reader='goldenhoop-vm-reader-'+scope['installation'].replace('-','')
        for username,verb,target,allow in (
            (writer,'create','pods',True),(writer,'get','nodes/'+node,False),(writer,'get','secrets',False),
            (writer,'create','pods/binding',False), (reader,'get','pods',True),(reader,'patch','pods',False),
            (reader,'get','nodes/'+node,True),(reader,'get','nodes/not-registered',False),
            (reader,'list','nodes',False),(reader,'get','namespaces/default',False),
        ):
            self.can(namespace,username,verb,target,allow)
        return dict(objects=found,namespace_uid=uid,node_uid=node_uid,exact_reapply=True,
                    stale_node_and_unregistered_pool_refused=True,scoped_identities_enforced=True)

    def verify_wizard(self):
        # Fresh namespaces avoid touching the separately tested manual installation objects.
        script = self.operator.with_name('goldenhoop-cluster.py')
        assert script.is_file()
        receipts = {}
        for backend in ('gvisor', 'kata', 'firecracker'):
            namespace = 'gh-wizard-' + backend
            uid = self.namespace(namespace, 'restricted' if backend == 'firecracker' else 'baseline')
            scope = {'namespace': namespace, 'namespaceUid': uid}
            if backend == 'firecracker':
                node = self.cluster.node
                scope.update(installation=str(uuid4()), pool='fixture', reservationImage=PINNED_FIXTURE_IMAGE,
                             eligibleNodes={node:self.observe('node',node)['metadata']['uid']})
            else:
                name = 'gh-installed-' + backend
                scope.update(installationId=str(uuid4()), runtimeClasses={name:self.observe('runtimeclass',name)['metadata']['uid']})
                section = {'runtimeClass':name, 'guardImage':PINNED_FIXTURE_IMAGE}
                if backend == 'gvisor':
                    scope.update(gvisorLoopback=section, agentImage=PINNED_FIXTURE_IMAGE)
                else:
                    section['agent'] = {'image':PINNED_FIXTURE_IMAGE, 'guestTaskLimit':128}
                    scope['kataDetached'] = section
            path = self.cluster.root / (backend + '-wizard-scope.json')
            path.write_text(json.dumps(scope), encoding='utf-8')
            node = self.cluster.node
            roles = {}
            for role in (("node",) if backend == "firecracker" else ("node","operator")):
                observation = {}
                def check_component(folder, result):
                    comp = result["component"]
                    assert comp["staged_on_installer_host"] and not comp["service_started"]
                    prog = folder / "component" / comp["binary"]
                    assert digest_file(prog) == comp["sha256"]
                    subprocess.run([str(prog), "--help"], check=True, stdout=subprocess.DEVNULL)
                    if role == "operator":
                        observation.update(verify_operator_service(script, folder, self.cluster.kubeconfig, self.cluster.context))
                placed = run_wizard(script, backend, path, self.cluster.kubeconfig, self.cluster.context, role=role,
                                    node=node if role=="node" else None, inspect_install=check_component)
                roles[role] = {"objects":placed["objects"], "component_sha256":placed["component"]["sha256"], **observation}
                # The role may observe original resources, never secrets; only the Pod operator may create a workload.
                ident = UUID(scope.get("installationId") or scope["installation"]).hex
                actor = "goldenhoop-" + ("reservations" if role=="operator" else "vm-reader" if backend=="firecracker" else "node-reader") + "-" + ident
                self.can(namespace, actor, "get", "pods", True)
                self.can(namespace, actor, "get", "secrets", False)
                self.can(namespace, actor, "create", "pods", role=="operator")
            receipt = run_wizard(script, backend, path, self.cluster.kubeconfig, self.cluster.context)
            same = run_wizard(script, backend, path, self.cluster.kubeconfig, self.cluster.context)
            assert same['objects'] == receipt['objects']
            receipts[backend] = {**receipt, 'reapply_same_uids':True, 'roles':roles}
        return {'wizard_sha256':digest_file(script), 'backends':receipts}

    def exercise(self):
        self.cluster.on_node('test','!','-e',OPERATOR)
        call(['docker','cp',self.operator,f'{self.cluster.node}:{OPERATOR}'],timeout=110)
        self.cluster.on_node('chmod','0755',OPERATOR)
        assert self.cluster.on_node('sha256sum',OPERATOR).split()[0]==self.report['operator_sha256']
        self.context=self.cluster.on_node('kubectl','--kubeconfig',ADMIN,'config','current-context')
        self.report['pod']=self.pod()
        self.report['firecracker']=self.firecracker()
        self.report['packaged_wizard']=self.verify_wizard()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for arg in ('kind','operator','output'):
        parser.add_argument('--'+arg,type=Path,required=True)
    parser.add_argument('--work-dir',type=Path,required=True)
    parser.add_argument('--source-commit')
    args=parser.parse_args()
    head=call(['git','rev-parse','HEAD'])
    if args.source_commit:
        assert args.source_commit==head
    paths=('Cargo.toml','Cargo.lock','crates/kubernetes/src/bin/operator.rs','crates/kubernetes/src/install.rs',
           'crates/kubernetes/src/lib.rs','crates/kubernetes/src/rbac.rs','crates/kubernetes/src/network.rs',
           'crates/kubernetes/src/node_vm.rs','crates/kubernetes/src/admission.rs','tests/kubernetes_bundle.py',
           'tests/kubernetes_installation_contract.py','tests/kubernetes_gvisor_stage.py',
           'tests/cluster_installer_roles.py','packaging/installer/cluster.py')
    report=dict(scope='actual Kubernetes API installation and authorization; no runtime boot or storage provisioning',
                checkout_base_commit=head,operator_sha256=digest_file(args.operator),result='failed',cleanup='unknown',
                source_files_sha256={name:digest_file(REPO/name) for name in paths})
    if args.source_commit:
        report['source_commit']=head
    with tempfile.TemporaryDirectory(prefix='gh-kube-installation-',dir=args.work_dir) as work:
        cluster=KindFixture(Path(work),args.kind)
        report['cluster']=cluster.name
        try:
            cluster.start()
            Contract(cluster,args.operator,report).exercise()
            report['result']='passed'
        except Exception as error:
            report['error']=str(error)
            report['failure_site']=[dict(file=Path(frame.filename).name,line=frame.lineno,function=frame.name)
                                    for frame in traceback.extract_tb(error.__traceback__)[-6:]]
        finally:
            try:
                cluster.close()
                report['owned_cluster_network_and_volumes_absent']=True
            except Exception as error:
                report.update(result='failed',cleanup_error=str(error))
    report['temporary_directory_absent']=not Path(work).exists()
    if report.get('owned_cluster_network_and_volumes_absent') and report['temporary_directory_absent']:
        report['cleanup']='complete'
    args.output.parent.mkdir(parents=True,exist_ok=True)
    with args.output.open('x',encoding='utf8') as out:
        json.dump(report,out,indent=2,sort_keys=True);out.write('\n')
    print(json.dumps({k:report.get(k) for k in ('result','cleanup','error','failure_site')}))
    return int(report['result']!='passed' or report['cleanup']!='complete')


if __name__=='__main__':
    raise SystemExit(main())
